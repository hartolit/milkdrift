<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { copy, matchesSummary } from '../lib/canvas';
  import { newMethodInput, readMethod, readUses, type MethodUseDraft } from '../lib/methods';
  import type { InputBinding, MethodCommandDto, MethodCommandRequest, MethodDto, MethodPageDto, MethodPreviewDto,
    MethodQueuedDto, MethodReceiptDto, MethodSelectionDto, MethodSummaryDto, TaskReadDto, TaskSessionDto, WorkflowReadDto } from '../lib/protocol.generated';
  import { DaemonError, type DaemonClient } from '../lib/transport';
  import { availableReviewers } from '../lib/review';
  import MethodCommand from './MethodCommand.svelte';
  import MethodTasks from './MethodTasks.svelte';

  let { client, session, workflow, details, taskLabel, disabled, draft = $bindable(), pending = $bindable(),
    onrefresh, onerror, onlibrary, onselect }: {
    client: DaemonClient; session: TaskSessionDto; workflow: WorkflowReadDto; details: TaskReadDto[];
    taskLabel: (id: string) => string;
    disabled: boolean; draft?: MethodUseDraft; pending: MethodCommandRequest | null;
    onrefresh: () => Promise<void>; onerror: (failure: unknown) => void; onlibrary: () => void; onselect: (id: string) => void;
  } = $props();

  let catalog = $state<MethodSummaryDto[]>([]);
  let uses = $state<MethodQueuedDto[]>([]);
  let current = $state<MethodDto>();
  let preview = $state<{ result: MethodPreviewDto; selection: MethodSelectionDto; queued?: MethodQueuedDto }>();
  let command = $state<MethodCommand>();
  let loading = $state(false);
  let error = $state('');
  let notice = $state('');
  let reuseMethod = $state<string>();
  let message = $state<HTMLParagraphElement>();
  let heading = $state<HTMLHeadingElement>();
  let purpose = $state<HTMLTextAreaElement>();
  const lifetime = new AbortController();
  const locked = $derived(disabled || loading || !!pending || !workflow.can_edit);
  const reviewers = $derived(workflow.review?.is_owner && workflow.review.can_assess
    && workflow.review.direction && !workflow.review.direction.stopped && !workflow.review.direction.checks.length
    ? availableReviewers(session, workflow.review.direction.operations) : []);
  const local = $derived(workflow.tasks.flatMap(item => {
    const task = details.find(detail => detail.id === item.id);
    return task?.method_origin ? [task] : [];
  }));
  const stale = $derived(draft?.id && !uses.some(use => use.id === draft?.id && use.version === draft.version));
  let observed: number | undefined;

  $effect(() => {
    // An unattended activation changes the workflow even while the inspector
    // stays open. Preserve drafts and only refresh a list that is being viewed.
    const generation = workflow.generation;
    if (observed === generation) return;
    const first = observed === undefined;
    observed = generation;
    untrack(() => { if (first || (!draft && !preview && !pending)) void refresh(); });
  });
  onDestroy(() => lifetime.abort());

  function methodName(id: string) {
    return catalog.find(item => item.id === id)?.name ?? id;
  }

  function failedPrerequisites(selection: MethodSelectionDto) {
    return workflow.tasks.filter(task => selection.prerequisites[task.id] === 'success'
      && (task.state === 'failed' || task.state === 'stopped'));
  }

  function completedCorrections(id: string) {
    return details.filter(task => task.definition.corrective_of === id && task.state === 'completed'
      && workflow.tasks.some(summary => summary.id === task.id && matchesSummary(task, summary)));
  }

  function waitingReason(reason: string, selection: MethodSelectionDto) {
    if (reason.startsWith('capability capacity unavailable before entry:')) {
      return 'The executor is busy. This use can stay queued.';
    }
    for (const [id, predicate] of Object.entries(selection.prerequisites)) {
      const condition = predicate === 'success' ? 'Success' : 'Settled';
      if (reason === `Waiting for ${condition} of ${id}. Review the prerequisite or replace this use.`
        && workflow.tasks.some(task => task.id === id)) {
        const failed = failedPrerequisites(selection).find(task => task.id === id);
        if (failed) {
          const action = workflow.can_edit ? ' Choose Repair or replace to change the prerequisite.' : '';
          return `${taskLabel(id)} ${failed.state}. This use still requires that exact task to succeed.${action}`;
        }
        return `Waiting for ${taskLabel(id)} to ${predicate === 'success' ? 'succeed' : 'settle'}.`;
      }
    }
    return reason;
  }

  async function revealResult() {
    await tick();
    const target = message ?? heading ?? purpose;
    target?.focus();
    target?.scrollIntoView?.({ block: 'nearest' });
  }

  async function read(load: (signal: AbortSignal) => Promise<void>, focus = false) {
    if (loading) return;
    loading = true;
    const { signal } = lifetime;
    error = '';
    try { await load(signal); }
    catch (failure) {
      if (signal.aborted) return;
      error = failure instanceof Error ? failure.message : 'The daemon could not read this selection.';
      if (failure instanceof DaemonError && (failure.status === 401 || failure.code === 'daemon_identity_mismatch')) onerror(failure);
      if (failure instanceof DaemonError && failure.status === 403) {
        uses = [];
        preview = undefined;
        catalog = [];
        current = undefined;
        await onrefresh();
      }
    } finally {
      loading = false;
      if ((focus || error) && !signal.aborted) void revealResult();
    }
  }

  async function refresh() {
    preview = undefined;
    await read(async signal => {
      const [page, queue] = await Promise.all([
        client.request<MethodPageDto>('/v1/methods', undefined, signal),
        readUses(client, 'workflow_id', workflow.id, signal),
      ]);
      if (signal.aborted) return;
      catalog = page.items;
      uses = queue.items;
      if (draft) await select(draft.selection.method_id, draft, signal);
    });
  }

  async function queueConflict(reason: string) {
    await refresh();
    if (lifetime.signal.aborted || error) return;
    error = draft && !stale
      ? `${reason} Your draft is still here. Choose Preview method to review it again.`
      : reason;
    await revealResult();
  }

  async function select(methodId: string, previous: MethodUseDraft | undefined, signal: AbortSignal) {
    const method = await readMethod(client, methodId, signal);
    if (signal.aborted) return;
    current = method;
    const selection = previous ? copy(previous.selection) : {
      workflow_id: workflow.id, method_id: method.id, purpose: '', automatic: false, bindings: {}, prerequisites: {},
    };
    selection.method_id = methodId;
    draft = { id: previous?.id ?? null, version: previous?.version ?? 0, selection };
    preview = undefined;
  }

  function edit(id: string, use?: MethodQueuedDto) {
    if (!id || locked) return;
    notice = '';
    const previous = use ? { id: use.id, version: use.version, selection: use.selection } : draft;
    void read(signal => select(id, previous, signal), true);
  }

  function setBinding(selection: MethodSelectionDto, name: string, value: string) {
    // A blank text value is a deliberate input. Waiting uses an independent
    // workflow source so it never picks up a same-named value by accident.
    const input: InputBinding = value === 'text' ? { kind: 'inline', value: { kind: 'text', text: '' } }
      : { kind: 'supplied', name: value === 'later' ? newMethodInput(name) : value.slice('source:'.length), optional: false };
    selection.bindings = { ...selection.bindings, [name]: input };
  }

  function inspect(selection: MethodSelectionDto, queued?: MethodQueuedDto) {
    notice = '';
    const reviewed = copy(selection);
    void read(async signal => {
      const result = await client.request<MethodPreviewDto>('/v1/method-preview', reviewed, signal);
      if (!signal.aborted) preview = { result, selection: reviewed, queued };
    }, true);
  }

  function accepted(reply: MethodReceiptDto, action: MethodCommandDto) {
    reuseMethod = action.kind === 'queue' ? action.selection.method_id
      : action.kind === 'activate' && preview?.queued?.id === action.use_id ? preview.selection.method_id : undefined;
    notice = action.kind === 'activate' ? `Activation accepted. The daemon added ${Object.keys(reply.aliases).length} local tasks.`
      : action.kind === 'withdraw' ? 'Withdrew the queued use.'
      : action.kind === 'queue' && action.use_id ? 'Updated the queued use.' : 'Method queued.';
    draft = undefined;
    current = undefined;
    void refresh().then(revealResult);
    void onrefresh();
  }
</script>

{#snippet withdrawal(use: MethodQueuedDto, label?: string)}
  {#if workflow.can_edit}
    <button class="danger" aria-label={label && `Withdraw use · ${label}`} disabled={locked} onclick={() => command?.submit({
      kind: 'withdraw', use_id: use.id, expected_version: use.version,
    })}>Withdraw use</button>
  {/if}
{/snippet}

{#snippet inputs(selection: MethodSelectionDto)}
  {#each Object.entries(selection.bindings) as [name, input] (name)}
    <p>{name} · {input.kind === 'inline' && input.value.kind === 'text' ? input.value.text || 'Empty text'
      : input.kind === 'supplied' && workflow.supplied_inputs[input.name] ? `Workflow input · ${input.name}` : 'Supply later'}</p>
  {/each}
{/snippet}

{#snippet summary(selection: MethodSelectionDto, compact = false)}
  {#if !compact}<p>{selection.purpose}</p>{/if}
  {#if selection.reviewer}
    <p class="notice warning">Offered to {selection.reviewer} for ongoing assessment. The reviewer can start this use once while you’re away.</p>
  {:else}
    <p class="field-hint">{selection.automatic ? 'Activate automatically when ready' : 'Activate manually'}</p>
  {/if}
  {#each Object.entries(selection.prerequisites) as [id, predicate] (id)}
    <p>After {workflow.tasks.some(task => task.id === id) ? taskLabel(id) : id} · {predicate === 'success' ? 'success' : 'settlement, including failure'}</p>
  {/each}
  {#if compact && Object.keys(selection.bindings).length}
    <details><summary>Inputs ({Object.keys(selection.bindings).length})</summary>{@render inputs(selection)}</details>
  {:else}
    {@render inputs(selection)}
  {/if}
{/snippet}

<section aria-label="Methods in this workflow" class="method-uses">
  <h2>Use method</h2>
  <p>New tasks use this workflow’s permissions and budget. A saved method can change before activation.</p>
  {#if loading}<p role="status">Reading method choices…</p>{/if}
  {#if error}
    <p class="notice error" role="alert" tabindex="-1" bind:this={message}>{error}</p>
  {:else if notice}
    <p class="notice" role="status" tabindex="-1" bind:this={message}>{notice}</p>
    {#if workflow.can_edit && reuseMethod && !draft && catalog.some(item => item.id === reuseMethod)}
      <button disabled={locked} onclick={() => edit(reuseMethod!)}>Use again · {methodName(reuseMethod)}</button>
    {/if}
  {/if}
  {#if !preview}
    <button class="text-action" disabled={loading || !!pending} onclick={refresh}>Refresh methods</button>
    <button class="text-action" onclick={onlibrary}>Open method library</button>
  {/if}
  {#if preview}
    {@const { selection, result, queued } = preview}
    <h3 tabindex="-1" bind:this={heading}>Current preview · {methodName(selection.method_id)}</h3>
    {@render summary(selection)}
    {#each result.sources as source (source.id)}
      <p>{source.name} · generation {source.generation}</p>
    {/each}
    {#if result.blocked}<p class="notice warning">{waitingReason(result.blocked, selection)}</p>{/if}
    {#if result.tasks.some(task => task.definition.tools.length)}
      <p class="notice warning">This workflow allows {workflow.limits.tool_calls_per_task} tool calls per task and has used {workflow.active_execution_ms.toLocaleString()} of {workflow.limits.active_execution_ms.toLocaleString()} ms. Before starting, the daemon must reserve time for all allowed calls and replies. If that exceeds the remaining time, the task will fail before it runs. Adjust the call limit in Workflow → Review limits.</p>
    {/if}
    <MethodTasks tasks={result.tasks} exports={result.exports} {session} />
    <p class="field-hint">The daemon checks the latest saved instructions and approved access again at activation.</p>
    {@const changed = queued && (queued.interface !== result.interface || queued.envelope !== result.envelope)}
    {#if changed}
      <p class="notice warning">Parameters, results or permissions changed. Repair this use and review the new choices.</p>
    {/if}
    {#if queued}{@render withdrawal(queued)}{/if}
    <div class="inspector-actions review-actions">
      <button class="quiet" disabled={loading || !!pending} onclick={() => { preview = undefined; void revealResult(); }}>{queued ? 'Back to queue' : 'Edit choices'}</button>
      {#if queued && result.blocked}
        <button disabled={loading || !!pending} onclick={() => inspect(selection, queued)}>Check again</button>
      {/if}
      {#if queued && !changed && workflow.can_edit}
        <button class="primary" disabled={locked || !!result.blocked} onclick={() => command?.submit({
          kind: 'activate', use_id: queued.id, expected_version: queued.version,
        })}>Activate method</button>
      {:else if !queued && draft}
        <button class="primary" disabled={locked} onclick={() => command?.submit({
          kind: 'queue', use_id: draft!.id, expected_version: draft!.version, selection,
          interface: result.interface, envelope: result.envelope,
        })}>{draft.id ? 'Update queued use' : 'Queue method'}</button>
      {/if}
    </div>
  {:else}
    {#if workflow.can_edit}
      <fieldset disabled={locked}>
        <label>{draft?.id ? 'Use or replace method' : 'Choose method'}
          <select value={draft?.selection.method_id ?? ''} onchange={event => edit(event.currentTarget.value)}>
            <option value="" disabled>Choose a saved method</option>
            {#each catalog as method (method.id)}
              <option value={method.id}>{method.name}{catalog.some(other => other.name === method.name && other.id !== method.id) ? ` · ${method.id}` : ''}</option>
            {/each}
          </select>
        </label>
        {#if draft && current}
          {@const choice = draft.selection}
          {@const missing = Object.keys(current.template.parameters).filter(name => !Object.hasOwn(choice.bindings, name))}
          {@const needsText = !!choice.reviewer && Object.values(choice.bindings).some(input => input.kind !== 'inline')}
          <label>Purpose<textarea bind:this={purpose} bind:value={choice.purpose} rows="2" maxlength="512" placeholder="Why does this workflow need the method?"></textarea></label>
          {#each Object.entries(current.template.parameters) as [name, kind] (name)}
            {@const input = Object.hasOwn(choice.bindings, name) ? choice.bindings[name] : undefined}
            {@const supplied = input?.kind === 'supplied' && Object.hasOwn(workflow.supplied_inputs, input.name)}
            <label>{name} · {kind === 'late_text' ? 'Can arrive after activation' : 'Needed to activate'}
              <select value={!input ? '' : input.kind === 'inline' ? 'text' : supplied && input.kind === 'supplied' ? `source:${input.name}` : 'later'}
                onchange={event => setBinding(choice, name, event.currentTarget.value)}>
                <option value="" disabled>Choose how to supply this input</option>
                <option value="text">Enter text</option>
                <option value="later" disabled={!!choice.reviewer}>Supply later</option>
                {#each Object.entries(workflow.supplied_inputs) as [source, value] (source)}
                  <option value={`source:${source}`} disabled={!!choice.reviewer || value.availability !== 'available'}>
                    {value.value?.name ?? value.value?.text?.slice(0, 60) ?? value.availability} · {source}
                  </option>
                {/each}
              </select>
            </label>
            {#if input?.kind === 'inline' && input.value.kind === 'text'}
              <label>Text for {name}<textarea bind:value={input.value.text} rows="2" maxlength={session.input_limit_bytes}></textarea></label>
            {:else if choice.reviewer && input}
              <p class="notice warning">Choose Enter text for {name} or keep this use manual.</p>
            {:else if input && !supplied}
              <p class="field-hint">{kind === 'late_text' ? 'Supply the missing input on the canvas after activation.' : 'Use Repair or replace to enter text before activation.'}</p>
            {/if}
          {/each}
          {#each Object.keys(choice.bindings).filter(name => !Object.hasOwn(current!.template.parameters, name)) as name (name)}
            <button onclick={() => delete choice.bindings[name]}>Remove obsolete parameter · {name}</button>
          {/each}
          {#each failedPrerequisites(choice) as failed (failed.id)}
            <p class="notice warning">{taskLabel(failed.id)} {failed.state}. Change the success requirement under Activation prerequisites.</p>
            {#each completedCorrections(failed.id) as correction (correction.id)}
              <button type="button" onclick={() => {
                delete choice.prerequisites[failed.id];
                choice.prerequisites[correction.id] = 'success';
              }}>Require {taskLabel(correction.id)} instead of {taskLabel(failed.id)}</button>
            {/each}
          {/each}
          <details>
            <summary>Activation prerequisites ({Object.keys(choice.prerequisites).length})</summary>
            {#each workflow.tasks as task (task.id)}
              <label>Prerequisite · {taskLabel(task.id)} · {task.state}
                <select value={choice.prerequisites[task.id] ?? ''} onchange={event => {
                  const value = event.currentTarget.value;
                  if (value === 'success' || value === 'settled') choice.prerequisites[task.id] = value;
                  else delete choice.prerequisites[task.id];
                }}>
                  <option value="">No prerequisite</option>
                  <option value="success">Wait for success</option>
                  <option value="settled">Wait for settlement, including failure</option>
                </select>
              </label>
            {/each}
            {#each Object.keys(choice.prerequisites).filter(id => !workflow.tasks.some(task => task.id === id)) as id (id)}
              <p>Outside this page · {id} · {choice.prerequisites[id]}</p>
              <button onclick={() => delete choice.prerequisites[id]}>Remove prerequisite · {id}</button>
            {/each}
          </details>
          {#if !choice.reviewer}
            <label class="checkbox-label"><input type="checkbox" bind:checked={choice.automatic} /> Activate automatically when ready, even if this client closes</label>
          {/if}
          {#if !choice.automatic && (reviewers.length || choice.reviewer)}
            <label>Offer to an objective reviewer
              <select value={choice.reviewer ?? ''} onchange={(event) => {
                if (event.currentTarget.value) choice.reviewer = event.currentTarget.value;
                else delete choice.reviewer;
              }}>
                <option value="">Keep manual</option>
                {#if choice.reviewer && !reviewers.some(op => op.capability === choice.reviewer)}
                  <option value={choice.reviewer} disabled>Unavailable · {choice.reviewer}</option>
                {/if}
                {#each reviewers as op (op.capability)}
                  <option value={op.capability}>{session.authoring.find(item => item.capability.id === op.capability && item.generation === op.generation)?.label ?? op.capability} · generation {op.generation}</option>
                {/each}
              </select>
            </label>
            {#if choice.reviewer}
              <p class="field-hint">Purpose guides the reviewer. Use Activation prerequisites to wait for an existing task. Enter inputs as text. Queue up to eight offers before starting ongoing review in Workflow.</p>
            {/if}
          {/if}
          {#if stale && !loading}
            <p class="notice warning">This use changed or left the queue. Discard this draft to review the latest state.</p>
          {/if}
          {#if missing.length}
            <p class="field-hint">Choose how to supply {missing.join(', ')} before previewing. {choice.reviewer ? 'Choose Enter text for each input.' : 'You can select Supply later.'}</p>
          {/if}
          <button disabled={!choice.purpose.trim() || !!missing.length || needsText || !!stale} onclick={() => inspect(choice)}>Preview method</button>
        {/if}
      </fieldset>
    {/if}
    {#if draft && !pending}<button class="quiet" disabled={loading} onclick={() => { draft = undefined; current = undefined; error = ''; }}>Discard use draft</button>{/if}
    {#if !draft}
      <h3>{loading ? 'Queued uses' : `Queued uses (${uses.length})`}</h3>
      {#if workflow.can_edit && uses.length}
        <p class="field-hint">You can withdraw a waiting use even when method history is full. This releases its prerequisites without starting any tasks.</p>
      {/if}
      {#each uses as use, index (use.id)}
        {@const repeated = uses.some(other => other.id !== use.id && other.selection.purpose === use.selection.purpose)}
        {@const title = repeated ? `${use.selection.purpose} · Use ${index + 1}` : use.selection.purpose}
        {@const label = uses.length > 1 ? title : undefined}
        <article class="method-step" aria-label={title}>
          <h3>{title}</h3>
          <p>{methodName(use.selection.method_id)} · version {use.version}</p>
          {@render summary(use.selection, true)}
          {#if use.blocked}<p class="notice warning">{waitingReason(use.blocked, use.selection)}</p>{/if}
          <button aria-label={label && `Preview queued use · ${label}`} disabled={loading || !!pending} onclick={() => inspect(use.selection, use)}>Preview queued use</button>
          {#if workflow.can_edit}
            <button aria-label={label && `Repair or replace · ${label}`} disabled={locked} onclick={() => edit(use.selection.method_id, use)}>Repair or replace</button>
          {/if}
          {@render withdrawal(use, label)}
        </article>
      {/each}
      {#if local.length}
        <h3>Method tasks on this page</h3>
        {#each local as task (task.id)}
          <button class="connection-row" onclick={() => onselect(task.id)}>Open {taskLabel(task.id)} · {task.state}{task.method_origin?.local_changes ? ' · Edited locally' : ''}</button>
        {/each}
      {/if}
    {/if}
  {/if}
  <MethodCommand bind:this={command} {client} workflowId={workflow.id} bind:pending {onerror}
    onaccepted={accepted} onrefused={refresh} onqueueconflict={queueConflict} />
</section>
