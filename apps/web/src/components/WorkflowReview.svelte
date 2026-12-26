<script lang="ts">
  import { tick } from 'svelte';
  import { copy, detailScope } from '../lib/canvas';
  import { saveBlob } from '../lib/presentation';
  import type { CheckApprovalDto, DirectionPreviewDto, DirectionPreviewRequest, ProtectedCheckDto, RecentAcceptanceDto, TaskReadDto, TaskSessionDto, WorkflowDecisionDto, WorkflowOperationDto, WorkflowReadDto, WorkflowReceipt } from '../lib/protocol.generated';
  import { canGuide, confirmationLabels, decisionLabels, type DecisionDraft, type Guide } from '../lib/review';
  import { DaemonError, type DaemonClient } from '../lib/transport';
  import DecisionEditor from './DecisionEditor.svelte';

  let { workflow, session, client, details, disabled, capacityBlocked, draft = $bindable(), onguide, onrefresh, onerror }: {
    workflow: WorkflowReadDto; session: TaskSessionDto; client: DaemonClient; details: TaskReadDto[];
    disabled: boolean; capacityBlocked: boolean; draft?: DecisionDraft;
    onguide: (change: Guide, generation: number) => Promise<void>;
    onrefresh: (accessDenied: boolean) => Promise<void>; onerror: (failure: unknown) => void;
  } = $props();

  const review = $derived(workflow.review);
  const direction = $derived(review?.direction);
  const completed = $derived(!!direction && workflow.state === 'completed');
  const base = $derived('/v1/workflows/' + encodeURIComponent(workflow.id));
  const scope = $derived(JSON.stringify([session.daemon_id, session.actor_id, detailScope(workflow),
    session.authoring.map(({ capability, generation, supports_tools }) => [capability, generation, supports_tools]),
    workflow.generation, workflow.updated_at, workflow.expired_tasks, completed]));
  let reading = $state(false);
  let error = $state('');
  let preview = $state<{ decision: WorkflowDecisionDto; result: DirectionPreviewDto }>();
  let evidence = $state<TaskReadDto>();
  let receipt = $state<WorkflowReceipt>();
  let heading = $state<HTMLHeadingElement>();
  let evidenceHeading = $state<HTMLHeadingElement>();
  let controller = new AbortController();
  const locked = $derived(disabled || reading);

  // Keep the person's draft across refreshes. Proofs and scoped reads live
  // only while the same review is open against this snapshot.
  $effect(() => {
    const observed = scope;
    return () => {
      controller.abort();
      controller = new AbortController();
      if (observed !== scope && (reading || preview)) error = 'The workflow or your access changed. Review the current details and preview again.';
      preview = undefined;
      evidence = undefined;
      receipt = undefined;
      reading = false;
    };
  });

  async function read(load: (signal: AbortSignal) => Promise<void>) {
    if (reading) return;
    const { signal } = controller;
    reading = true;
    error = '';
    try { await load(signal); }
    catch (failure) {
      if (signal.aborted) return;
      error = failure instanceof Error ? failure.message : 'The review could not be loaded.';
      if (failure instanceof DaemonError && failure.code !== 'daemon_identity_mismatch' && (failure.status === 403 || failure.status === 409)) {
        preview = undefined;
        evidence = undefined;
        receipt = undefined;
        await onrefresh(failure.status === 403);
      } else onerror(failure);
    } finally { if (!signal.aborted) reading = false; }
  }
  function taskLabel(id: string) {
    const task = workflow.tasks.find((item) => item.id === id);
    return task ? `${task.title} · ${id}` : id;
  }
  async function showEvidence(id: string) {
    evidence = undefined;
    await read(async (signal) => {
      const task = await client.request<TaskReadDto>(`${base}/tasks/${encodeURIComponent(id)}`, undefined, signal);
      if (signal.aborted) return;
      if (task.id !== id) throw new Error('This response did not identify the selected task.');
      evidence = task;
      await tick();
      evidenceHeading?.focus();
    });
  }
  function download(id: string, bytes: number) {
    void read(async (signal) => {
      const data = await client.downloadPublication(id, bytes, session.task_output_limit_bytes, signal);
      if (!signal.aborted) saveBlob('evidence.bin', data);
    });
  }
  function showReceipt(item: RecentAcceptanceDto) {
    receipt = undefined;
    void read(async (signal) => {
      const reply = await client.request<WorkflowReceipt>(`/v1/workflow-requests/${encodeURIComponent(item.request_id)}`, undefined, signal);
      if (signal.aborted) return;
      if (reply.workflow_id !== workflow.id || reply.request_id !== item.request_id || reply.generation !== item.generation) {
        throw new Error('This receipt does not match the selected request, workflow and generation.');
      }
      receipt = reply;
    });
  }
  function canReview(decision: WorkflowDecisionDto) {
    return !direction?.stopped && (decision.kind === 'enroll') === !direction
      && (!completed || decision.kind === 'redirect' || decision.kind === 'stop')
      && canGuide(workflow, decision);
  }
  async function start(decision: WorkflowDecisionDto) {
    if (locked || draft || capacityBlocked || !canReview(decision)) return;
    draft = { generation: workflow.generation, decision };
    error = '';
    await tick();
    heading?.focus();
  }
  async function inspect() {
    if (locked || !draft || !canReview(draft.decision)) return;
    const request: DirectionPreviewRequest = { expected_generation: workflow.generation, decision: copy(draft.decision) };
    await read(async (signal) => {
      const result = await client.request<DirectionPreviewDto>(`${base}/direction-preview`, request, signal);
      if (signal.aborted || !draft || !canReview(request.decision)) return;
      if (result.generation !== workflow.generation || !result.proof) throw new Error('The review is stale or incomplete. Refresh and preview again.');
      preview = { decision: request.decision, result };
      await tick();
      heading?.focus();
    });
  }
  function confirm() {
    if (locked || !preview || preview.result.generation !== workflow.generation || !canReview(preview.decision)) return;
    const { decision, result } = preview;
    preview = undefined;
    void onguide({ kind: 'guide', decision: copy(decision), preview: result.proof }, result.generation);
  }
</script>

{#snippet operations(items: WorkflowOperationDto[])}
  <ul>
    {#each items as item (JSON.stringify([item.capability, item.operation]))}
      <li>{item.capability} · {item.operation} · generation {item.generation}
        <small>{item.allow_tools ? 'Tools allowed' : 'No tools'} · {item.allow_writes ? 'Writes allowed' : 'No writes'}</small>
      </li>
    {/each}
  </ul>
{/snippet}

{#snippet requirement(check: ProtectedCheckDto)}
  <strong>{check.name}</strong> · {check.owner_approval ? 'Original owner approval' : 'Direct approval'}
  <p>{check.output} must equal <code>{JSON.stringify(check.positive)}</code></p>
  <button class="quiet" disabled={reading} onclick={() => showEvidence(check.verifier)}>View verifier · {taskLabel(check.verifier)}</button>
{/snippet}

{#snippet approval(item: CheckApprovalDto)}
  <p>Approved by {item.actor} at generation {item.generation} · {item.reason}</p>
  <small>Evidence digest · {item.evidence}</small>
{/snippet}

<section class="review" aria-label="Workflow decisions">
  {#if review && direction}
    <h3>Current direction · generation {direction.version}</h3>
    <p class="objective">{direction.objective}</p>
    <p>Why · {direction.reason}</p>
    {#if direction.dissent}<button class="quiet" disabled={reading} onclick={() => showEvidence(direction.dissent!)}>View challenge · {taskLabel(direction.dissent)}</button>{/if}
    <p class="notice">{review.next_decision}</p>
    <details>
      <summary>Authorized operations and effects</summary>
      {@render operations(direction.operations)}
    </details>
    {#each [['Held', review.held], ['Carried forward', review.carried], ['Protected', review.protected], ['Unsettled effects', review.outstanding]] as line (line[0])}
      {#if Array.isArray(line[1]) && line[1].length}
        <p><strong>{line[0]} on this page</strong></p>
        <ul>{#each line[1] as task (task)}<li>{taskLabel(task)}</li>{/each}</ul>
      {/if}
    {/each}
    {#if direction.checks.length}<h3>Protected checks</h3>{/if}
    {#each direction.checks as check (check.name)}
      <div class="obligation">
        {@render requirement(check)}
        {#if Object.hasOwn(direction.approvals, check.name)}
          {@render approval(direction.approvals[check.name])}
        {:else}
          {@const decision = { kind: 'attest' as const, check: check.name, reason: '' }}
          <p>Approval pending</p>
          {#if !draft && canReview(decision)}
            <button disabled={locked || capacityBlocked} onclick={() => start(decision)}>Approve evidence for {check.name}</button>
          {/if}
        {/if}
      </div>
    {/each}
    {#if direction.changes.length}
      <details>
        <summary>Recent decisions</summary>
        {#each direction.changes as change (change.generation)}
          <p><strong>{change.action}</strong> · {change.actor} · generation {change.generation}</p>
          <p>{change.reason}</p>
          {#each Object.entries(change.superseded) as [name, old] (name)}
            <strong>Reopened · {name}</strong>
            {@render approval(old)}
          {/each}
        {/each}
      </details>
    {/if}
  {/if}
  {#if review?.recent.length}
    <details>
      <summary>Your recent acceptances</summary>
      {#each review.recent as item (item.request_id)}
        <button class="connection-row" disabled={reading} onclick={() => showReceipt(item)}>Find receipt · generation {item.generation} · {item.request_id}</button>
      {/each}
      {#if receipt}<p role="status">Receipt confirmed · {receipt.request_id} · workflow {receipt.workflow_id} · generation {receipt.generation}</p>{/if}
    </details>
  {/if}
  {#if evidence}
    <h3 tabindex="-1" bind:this={evidenceHeading}>Evidence · {evidence.definition.title}</h3>
    <small>{evidence.id} · version {evidence.version} · {evidence.state}</small>
    {#if evidence.frozen}
      <p>{evidence.definition.capability.id} · generation {evidence.frozen.capability_generation}</p>
      {#each Object.entries(evidence.frozen.inputs) as [name, input] (name)}
        {@const source = evidence.definition.inputs[name]}
        <p>{name} · {input.restricted ? 'Restricted input' : input.artifact_id ?? input.kind}</p>
        {#if !input.restricted && input.digest}<small>Input digest · {input.digest}</small>{/if}
        {#if !input.restricted && input.artifact_id && source?.kind === 'task_output'}
          <button class="quiet" disabled={reading} onclick={() => showEvidence(source.task)}>View source · {source.output} · {taskLabel(source.task)}</button>
        {/if}
      {/each}
    {/if}
    {#if evidence.result_restricted}
      <p>Access to this result is restricted.</p>
    {:else if evidence.result}
      {#if !evidence.result.text_unavailable}
        <pre>{evidence.result.text}</pre>
        {#if evidence.result.text_truncated}<p>Only part of this result is shown.</p>{/if}
      {/if}
      {#each Object.entries(evidence.result.outputs) as [name, output] (name)}
        {#if output.available && output.artifact_id}
          <button class="quiet" disabled={reading} onclick={() => download(output.artifact_id!, output.bytes)}>Download {name} · {output.bytes} bytes</button>
          <small>{output.artifact_id}</small>
        {:else}<p>{name} is unavailable.</p>{/if}
      {/each}
    {:else}<p>No retained result is available yet.</p>{/if}
    <button class="quiet" onclick={() => evidence = undefined}>Close evidence</button>
  {/if}
  {#if draft}
    <h3 tabindex="-1" bind:this={heading}>{preview ? 'Review' : 'Draft'} · {decisionLabels[draft.decision.kind]}</h3>
    {#if !canReview(draft.decision)}
      <p class="notice warning">This decision is unavailable. Your draft is retained.</p>
    {:else if preview}
      {@const decision = preview.decision}
      {@const result = preview.result}
      <p>Workflow generation {result.generation} · {session.actor_id}</p>
      {#if 'objective' in decision}<p>New objective · {decision.objective}</p>{/if}
      {#if decision.kind === 'enroll'}{@render operations(decision.operations)}{/if}
      {#if decision.kind === 'redirect' && decision.dissent}<p>Challenge · {taskLabel(decision.dissent)}</p>{/if}
      {#if decision.kind === 'attest'}<p>Approve · {decision.check}</p>{/if}
      <p>Reason · {decision.reason}</p>
      {#if decision.kind === 'amend' || decision.kind === 'redirect'}
        <p class="notice warning">All previous approvals reopen. Earlier evidence and decisions remain in the history.</p>
      {/if}
      <h3>Checks after this decision</h3>
      {#each result.checks as check (check.name)}<div class="obligation">{@render requirement(check)}</div>{:else}<p>No protected checks.</p>{/each}
      <h3>Permission before and after</h3>
      {#if result.additional}
        {@const other = result.additional}
        <p class="notice warning">Beyond this preview, {other.withdrawn} tasks lose permission, {other.released} gain it, {other.retained} stay permitted and {other.held} stay held. Of these, {other.outstanding} have outstanding effects. Review the workflow pages before accepting.</p>
      {/if}
      <p>Entered work can still settle and incur charges. Permission alone does not start work.</p>
      <ul>
        {#each result.tasks as task (task.task)}
          <li><strong>{task.title} · {task.state}</strong>
            <small>{task.task} · version {task.version} · {task.entered ? 'Entered' : task.frozen ? 'Frozen before entry' : 'Unstarted'}</small>
            {task.currently_permitted ? 'Permitted' : 'Held'} → {task.permitted ? 'Permitted' : 'Held'}
            {#each task.paths as path (path.path)}<small>{path.write ? 'Write' : 'Read'} · {path.path}</small>{/each}
          </li>
        {/each}
      </ul>
      {#if result.evidence.length}
        <h3>Evidence for this decision</h3>
        {#each result.evidence as item (JSON.stringify([item.task, item.output]))}
          <button class="connection-row" disabled={reading} onclick={() => showEvidence(item.task)}>View {item.output} · {taskLabel(item.task)}</button>
          <small>Artifact · {item.artifact_id}</small>
          <small>Digest · {item.digest}</small>
        {/each}
      {/if}
      <p>The decision is submitted separately. Your drawing and any pause stay in place.</p>
      <div class="inspector-actions">
        <button class="quiet" disabled={locked} onclick={() => preview = undefined}>Edit decision</button>
        <button class={decision.kind === 'stop' ? 'danger' : 'primary'} disabled={locked} onclick={confirm}>{confirmationLabels[decision.kind]}</button>
      </div>
    {:else}
      {#if draft.generation !== workflow.generation}
        <p class="notice warning">This draft started at generation {draft.generation}. Compare your choices with generation {workflow.generation} before previewing.</p>
      {/if}
      {#if workflow.next_task_cursor || workflow.tasks.length < workflow.task_count}
        <p>Choices show accepted tasks on this page. You can change pages without losing your draft.</p>
      {/if}
      <form onsubmit={(event) => { event.preventDefault(); void inspect(); }}>
        <fieldset disabled={locked}>
          <DecisionEditor {workflow} {details} {session} bind:decision={draft.decision} />
          <button class="primary" type="submit">Preview decision</button>
        </fieldset>
      </form>
    {/if}
    {#if !preview}<button class="quiet" disabled={locked} onclick={() => { draft = undefined; error = ''; }}>Discard decision</button>{/if}
  {:else if review && !direction?.stopped}
    <div class="inspector-actions">
      {#if !direction && review.can_steer}
        <button disabled={locked || capacityBlocked} onclick={() => start({ kind: 'enroll', objective: '', reason: '', operations: [], carry: [], checks: [] })}>{decisionLabels.enroll}</button>
      {:else if direction}
        {#if review.can_steer}
          <button disabled={locked || capacityBlocked} onclick={() => start({ kind: 'redirect', objective: '', reason: '', dissent: null, carry: [] })}>{decisionLabels.redirect}</button>
        {/if}
        {#if !completed && review.can_amend}
          <button disabled={locked || capacityBlocked} onclick={() => start({ kind: 'amend', checks: copy(direction.checks), reason: '' })}>{decisionLabels.amend}</button>
        {/if}
        {#if review.can_steer}
          {#if !completed}<button disabled={locked || capacityBlocked} onclick={() => start({ kind: 'finish', reason: '' })}>{decisionLabels.finish}</button>{/if}
          {#if workflow.can_stop}<button class="danger" disabled={locked || capacityBlocked} onclick={() => start({ kind: 'stop', reason: '' })}>{decisionLabels.stop}</button>{/if}
        {/if}
      {/if}
    </div>
  {/if}
  {#if reading}<p role="status">Reading from the daemon…</p>{/if}
  {#if error}<p role="alert" class="notice warning">{error}</p>{/if}
</section>

<style>
  .review { font-size: .82rem; line-height: 1.5; margin-block: 14px; }
  .review :global(small) { display: block; color: var(--muted); overflow-wrap: anywhere; }
  .review :global(fieldset) { min-width: 0; border: 0; margin: 0 0 12px; padding: 0; }
  .review :global(legend) { font-weight: 600; margin-bottom: 8px; }
  .review :global(button) { max-width: 100%; padding: 8px 10px; white-space: normal; overflow-wrap: anywhere; font-size: .78rem; }
  .review ul { padding-inline-start: 18px; }
  .review li { margin-bottom: 8px; }
  .objective { white-space: pre-wrap; font-size: .95rem; }
  .obligation { padding: 12px; background: #192134; border-radius: 9px; margin-block: 10px; }
</style>
