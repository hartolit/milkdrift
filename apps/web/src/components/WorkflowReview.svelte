<script lang="ts">
  import { tick } from 'svelte';
  import { copy, detailScope, matchesSummary } from '../lib/canvas';
  import { heldLabel, readableReason, reviewDecisionLabel, modelLimitNotice, resultPreview, saveBlob, stateLabel } from '../lib/presentation';
  import type { AssessmentDto, AssessmentDecisionDto, CheckApprovalDto, DirectionPreviewDto, DirectionPreviewRequest, ProtectedCheckDto, RecentAcceptanceDto, TaskReadDto, TaskSessionDto, WorkflowDecisionDto, WorkflowOperationDto, WorkflowReadDto, WorkflowReceipt } from '../lib/protocol.generated';
  import { availableReviewers, canStartReview, evidenceSources, reviewTargets, operationDetails, effectLabel, canGuide, confirmationLabels, decisionLabels, type DecisionDraft, type Guide } from '../lib/review';
  import { DaemonError, type DaemonClient } from '../lib/transport';
  import DecisionEditor from './DecisionEditor.svelte';
  import OutputDownloads from './OutputDownloads.svelte';
  import CommandResults from './CommandResults.svelte';
  import { commandResults } from '../lib/command-results';

  let { workflow, session, client, details, fromAnswer, disabled, capacityBlocked, draft = $bindable(), onguide, onrefresh, onerror }: {
    workflow: WorkflowReadDto; session: TaskSessionDto; client: DaemonClient; details: TaskReadDto[];
    fromAnswer?: string; disabled: boolean; capacityBlocked: boolean; draft?: DecisionDraft;
    onguide: (change: Guide, generation: number) => Promise<void>;
    onrefresh: (accessDenied: boolean) => Promise<void>; onerror: (failure: unknown) => void;
  } = $props();

  const review = $derived(workflow.review);
  const direction = $derived(review?.direction);
  const assessments = $derived(review?.assessments ?? []);
  const ongoing = $derived(assessments.filter((item) => item.status !== 'disabled'));
  const reviewers = $derived(availableReviewers(session, direction?.operations ?? []));
  const missingPermission = $derived(draft?.decision.kind === 'enroll'
    && draft.decision.operations.some(op => !op.allow_writes && operationDetails(session, op)?.requires_allow_writes));
  const requirements = $derived(reviewTargets(workflow));
  const completed = $derived(!!direction && workflow.state === 'completed');
  const base = $derived('/v1/workflows/' + encodeURIComponent(workflow.id));
  const scope = $derived(JSON.stringify([session.daemon_id, session.actor_id, detailScope(workflow),
    session.authoring.map(({ capability, generation, supports_tools, supports_assessment, requires_allow_writes, side_effect }) =>
      [capability, generation, supports_tools, supports_assessment, requires_allow_writes, side_effect]),
    workflow.generation, workflow.updated_at, workflow.expired_tasks, completed]));
  let reading = $state(false);
  let error = $state('');
  let preview = $state<{ decision: WorkflowDecisionDto; result: DirectionPreviewDto }>();
  let evidence = $state<TaskReadDto>();
  let receipt = $state<WorkflowReceipt>();
  let heading = $state<HTMLHeadingElement>();
  let current = $state<HTMLHeadingElement>();
  function focusStep(element?: HTMLElement) {
    element?.focus({ preventScroll: true });
    element?.scrollIntoView?.({ block: 'start' });
  }
  export function showCurrent() { focusStep(current); }
  let evidenceHeading = $state<HTMLHeadingElement>();
  let evidenceOrigin: HTMLButtonElement | undefined;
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
      evidenceOrigin = undefined;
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
        evidenceOrigin = undefined;
        receipt = undefined;
        await onrefresh(failure.status === 403);
      } else onerror(failure);
    } finally { if (!signal.aborted) reading = false; }
  }
  // Permission review concerns the recorded version, even if a draft renames it.
  function reviewTitle(id: string, version: number, title: string) {
    const origin = details.find(item => item.id === id && item.version === version)?.method_origin;
    return origin ? `${origin.purpose} · ${title}` : title;
  }
  function taskLabel(id: string) {
    const task = workflow.tasks.find((item) => item.id === id);
    if (!task) return id;
    const title = reviewTitle(id, task.version, task.title);
    return workflow.tasks.some(other => other.id !== id && reviewTitle(other.id, other.version, other.title) === title) ? `${title} · ${id}` : title;
  }
  // Only warn about results already visible to this viewer. A review
  // recommendation can refer to work that has since changed or left the page.
  function reviewResults(item: AssessmentDto) {
    const ids = new Set([...item.sources, ...item.decisions.flatMap(decision => decision.tasks)]);
    return details.filter(task => ids.has(task.id) && !task.result_restricted && task.result
      && workflow.tasks.some(row => matchesSummary(task, row)));
  }

  function reviewerLabel(id: string) {
    const operation = direction?.operations.find(op => op.capability === id && op.operation === 'model.generate');
    const model = operation && operationDetails(session, operation);
    return model && session.authoring.filter(entry => entry.label === model.label).length === 1 ? model.label : id;
  }
  async function showEvidence(id: string, origin?: HTMLButtonElement) {
    evidence = undefined;
    await read(async (signal) => {
      const task = await client.request<TaskReadDto>(`${base}/tasks/${encodeURIComponent(id)}`, undefined, signal);
      if (signal.aborted) return;
      if (task.id !== id) throw new Error('This response did not identify the selected task.');
      // Following an input from within the evidence replaces that view.
      // Keep the outside button as the way back through the whole chain.
      if (origin) evidenceOrigin = origin;
      evidence = task;
      await tick();
      evidenceHeading?.focus();
    });
  }
  function closeEvidence() {
    evidence = undefined;
    evidenceOrigin?.focus();
    evidenceOrigin = undefined;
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
  function existingReview(check: string) {
    return ongoing.find(item => item.check === check && item.version === direction?.version);
  }
  function canReview(decision: WorkflowDecisionDto) {
    if (decision.kind === 'attest' && direction && Object.hasOwn(direction.approvals, decision.check)) return false;
    if (decision.kind === 'disable_assessment' && !ongoing.some((item) => item.check === decision.check)) return false;
    if (decision.kind === 'assess' && (!requirements.length || !reviewers.length)) return false;
    return !direction?.stopped && (decision.kind === 'enroll') === !direction
      && (!completed || decision.kind === 'redirect' || decision.kind === 'stop')
      && canGuide(workflow, decision);
  }
  async function start(decision: WorkflowDecisionDto) {
    if (locked || draft || capacityBlocked || !canReview(decision)) return;
    draft = { generation: workflow.generation, decision };
    error = '';
    await tick();
    focusStep(heading);
  }
  const enrollment = { kind: 'enroll' as const, objective: '', reason: '', operations: [], carry: [], checks: [] };
  const assessment = { kind: 'assess' as const, check: '', reviewer: '', sources: [], round_limit: 0, stall_limit: 0, reason: '' };
  export async function setupReview() {
    if (draft) focusStep(heading);
    else if (!direction) await start(copy(enrollment));
    else if (canReview(assessment)) await start(copy(assessment));
    else focusStep(heading);
  }
  async function inspect() {
    if (locked || missingPermission || !draft || !canReview(draft.decision)) return;
    const request: DirectionPreviewRequest = { expected_generation: workflow.generation, decision: copy(draft.decision) };
    await read(async (signal) => {
      const result = await client.request<DirectionPreviewDto>(`${base}/direction-preview`, request, signal);
      if (signal.aborted || !draft || !canReview(request.decision)) return;
      if (result.generation !== workflow.generation || !result.proof) throw new Error('The review is stale or incomplete. Refresh and preview again.');
      preview = { decision: request.decision, result };
      await tick();
      focusStep(heading);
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
      {@const model = operationDetails(session, item)}
      <li>{model?.label ?? item.capability}{model ? ' · ' + effectLabel(model.side_effect) : ' · Check availability'}
        <details><summary>Operation details</summary>{item.capability} · {item.operation} · generation {item.generation}</details>
        <small>{item.allow_tools ? 'Tools allowed' : 'No tools'} · {item.allow_writes ? 'Writes allowed' : 'No writes'}</small>
      </li>
    {/each}
  </ul>
{/snippet}

{#snippet requirement(check: ProtectedCheckDto)}
  {@const verifier = workflow.tasks.find(task => task.id === check.verifier)}
  <strong>{check.name}</strong> · {check.owner_approval ? 'Original owner approval' : 'Direct approval'}
  <p>{check.output} must equal <code>{JSON.stringify(check.positive)}</code></p>
  {#if verifier}
    <p>Verifier · {stateLabel(verifier)}</p>
  {:else}
    <p>The verifier is outside this page. Choose View verifier to check its state.</p>
  {/if}
  <button class="quiet" disabled={reading} onclick={(event) => showEvidence(check.verifier, event.currentTarget)}>View verifier · {taskLabel(check.verifier)}</button>
{/snippet}

{#snippet approval(item: CheckApprovalDto)}
  <p>Approved by {item.actor} at generation {item.generation} · {item.reason}</p>
  <small>Evidence digest · {item.evidence}</small>
{/snippet}

{#snippet assessmentDecision(item: AssessmentDecisionDto, displayedReason?: string)}
  <p><strong>Decision · {reviewDecisionLabel(item.disposition)}</strong> · generation {item.generation}</p>
  {#if item.reason !== displayedReason}<p>{readableReason(item.reason)}</p>{/if}
  <button class="quiet" disabled={reading} onclick={(event) => showEvidence(item.source, event.currentTarget)}>{item.disposition === 'unavailable' ? 'Inspect review' : 'View reviewer response'} · {taskLabel(item.source)}</button>
  {#each item.tasks as id (id)}
    <button class="connection-row" disabled={reading} onclick={(event) => showEvidence(id, event.currentTarget)}>View added task · {taskLabel(id)}</button>
  {/each}
{/snippet}

<section class="review" aria-label="Workflow decisions">
  {#if review && !draft && !direction && review.can_steer}
    <h3>Guide this workflow</h3>
    <p>Set an objective and choose which tasks to keep.{review.is_owner && review.can_assess && session.authoring.some(item => item.supports_assessment) ? ' You can then start ongoing review so a model can check results and add work within your limits.' : ''}</p>
    <button disabled={locked || capacityBlocked} onclick={setupReview}>{decisionLabels.enroll}</button>
  {:else if review && direction}
    <h3 tabindex="-1" bind:this={current}>Current direction</h3>
    <p class="notice">{assessments.length ? 'Next step · ' : ''}{review.next_decision}</p>
    {#if !draft && canStartReview(workflow, session)}
      {#if !assessments.length}
        <p>Ongoing review is off. Choose a reviewer, evidence and round limits to let a model check results and add work while you’re away.</p>
      {/if}
      <button disabled={locked || capacityBlocked} onclick={setupReview}>{decisionLabels.assess}</button>
    {:else if !draft && !completed && !direction.stopped && canGuide(workflow, assessment) && !reviewers.length}
      <p class="field-hint">Ongoing review needs a reviewer model among the authorized operations. Check the model version and its permissions.</p>
    {/if}
    {#if assessments.length}
      <h3>{ongoing.length ? 'Ongoing review' : 'Earlier assessments'}</h3>
      {#if workflow.execution_grant}
        <details><summary>Execution permissions</summary><p>Owner’s execution grant · {workflow.execution_grant.grant_id} · revision {workflow.execution_grant.grant_revision}</p></details>
      {/if}
      {#each assessments as item (item.check)}
        {@const disable = { kind: 'disable_assessment' as const, check: item.check, reason: '' }}
        {@const disabledGrant = item.status === 'disabled'}
        {@const waitingOnDecision = !item.source && !completed && !direction.stopped && item.status === 'waiting' && item.version === direction.version}
        <article class="obligation" aria-label={`Assessment recorded under ${item.check}`}>
          <strong>{disabledGrant ? 'Earlier grant · ' : ''}{item.check} · {item.status}</strong>
          <p class:notice={item.status === 'waiting'} class:warning={item.status === 'waiting'}>{readableReason(item.reason)}</p>
          {#if item.status === 'watching' && item.version === direction.version && item.decisions[0]?.disposition === 'keep' && workflow.state === 'waiting'}
            <p class="notice">The reviewer chose to wait. It started no work and will check again when relevant evidence changes.{review.can_steer ? ' Use Redirect work to change the plan.' : ''}</p>
          {/if}
          {#if waitingOnDecision && item.decisions[0]?.disposition === 'malformed'}
            <p>No work was added from this reply. Open the reviewer response before trying again.
              {#if item.rounds >= item.round_limit}All authorized rounds have been used.
              {:else if item.streak >= item.stall_limit}The limit for rounds without progress has been reached.
              {:else}Automatic retries have stopped.{/if}
            </p>
          {/if}
          {#if waitingOnDecision && item.decisions[0]?.disposition === 'refused'}
            <p>The last proposal added no work. Check the reviewer’s response and the selected evidence.{item.rounds >= item.round_limit ? ' All authorized rounds have been used.' : ''}</p>
          {/if}
          {#if waitingOnDecision && item.decisions[0]?.disposition === 'propose_finish'}
            <p>The reviewer proposed finishing. The workflow is still open.{review.can_steer ? ' Review the results before choosing Finish workflow.' : ''}</p>
            {@const related = reviewResults(item)}
            {@const limited = related.filter(task => task.result && modelLimitNotice(task.result, resultPreview(task.result)))}
            {#if limited.length}
              <p class="notice warning">A model reached its output limit. Check what it finished before accepting this recommendation.</p>
              {#each limited as task (task.id)}
                <button class="connection-row" disabled={reading} onclick={(event) => showEvidence(task.id, event.currentTarget)}>Check incomplete result · {taskLabel(task.id)}</button>
              {/each}
            {/if}
          {/if}
          {#if waitingOnDecision}
            {#each reviewResults(item) as task (task.id)}
              {@const report = commandResults(task)}
              {#if report?.warning}
                <button class="connection-row" disabled={reading} onclick={(event) => showEvidence(task.id, event.currentTarget)}>{report.label} · {taskLabel(task.id)}</button>
              {/if}
            {/each}
          {/if}
          <p>Reviewer · {item.version === direction.version ? reviewerLabel(item.reviewer) : item.reviewer}{item.version !== direction.version ? ' · direction ' + item.version : ''}
            <small>Review history · {item.rounds} of {item.round_limit} rounds used · {item.streak} of {item.stall_limit} consecutive rounds without progress</small>
          </p>
          {#if item.gap && item.gap !== direction.objective}<p>Evidence gap · {item.gap}</p>{/if}
          {#if item.source}
            <button class="connection-row" disabled={reading} onclick={(event) => showEvidence(item.source!, event.currentTarget)}>View outstanding review · {taskLabel(item.source)}</button>
          {/if}
          {#if item.decisions.length}
            {#if !item.source}{@render assessmentDecision(item.decisions[0], item.reason)}{/if}
            {@const earlier = item.source ? item.decisions : item.decisions.slice(1)}
            {#if earlier.length}
              <details>
                <summary>Earlier review decisions</summary>
                {#each earlier as previous (previous.generation)}
                  {@render assessmentDecision(previous)}
                {/each}
              </details>
            {/if}
          {/if}
          {#if item.sources.length}
            <details>
              <summary>Selected evidence sources ({item.sources.length})</summary>
              {#each item.sources as id (id)}
                <button class="connection-row" disabled={reading} onclick={(event) => showEvidence(id, event.currentTarget)}>View evidence · {taskLabel(id)}</button>
              {/each}
            </details>
          {:else}<p class="field-hint">No additional evidence sources selected.</p>{/if}
          {#if !draft && !disabledGrant && item.version === direction.version && requirements.includes(item.check)}
            {@const edit = { kind: 'assess' as const, check: item.check, reviewer: reviewers.some(op => op.capability === item.reviewer) ? item.reviewer : '',
              sources: item.sources, round_limit: item.round_limit, stall_limit: item.stall_limit, reason: '' }}
            {#if canReview(edit)}
              <button disabled={locked || capacityBlocked} onclick={() => start(copy(edit))}>Edit review for {item.check}</button>
            {/if}
          {/if}
          {#if !draft && canReview(disable)}
            <button disabled={locked || capacityBlocked} onclick={() => start(disable)}>Disable review for {item.check}</button>
          {/if}
        </article>
      {/each}
    {/if}
    <p class="objective">{direction.objective}</p>
    <p>Why · {direction.reason}</p>
    {#if direction.dissent}<button class="quiet" disabled={reading} onclick={(event) => showEvidence(direction.dissent!, event.currentTarget)}>View challenge · {taskLabel(direction.dissent)}</button>{/if}
    <details>
      <summary>Authorized operations and effects</summary>
      <p>Current direction · generation {direction.version}</p>
      {@render operations(direction.operations)}
    </details>
    {#if review.held.length}
      <p><strong>Outside the current direction on this page</strong></p>
      <ul>
        {#each review.held as id (id)}
          {@const task = workflow.tasks.find(item => item.id === id)}
          <li>{taskLabel(id)}{task ? ` · ${stateLabel(task)} · ${heldLabel(task)}` : ''}</li>
        {/each}
      </ul>
    {/if}
    {#each [['Carried forward', review.carried], ['Protected', review.protected], ['Unsettled effects', review.outstanding]] as line (line[0])}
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
          {#if !review.can_attest}
            <p class="field-hint">Your current grant does not allow approval.</p>
          {:else if check.owner_approval && !review.is_owner}
            <p class="field-hint">Only the original owner can approve this check.</p>
          {:else if canReview(decision)}
            <p class="field-hint">Use View verifier to inspect the inputs and result. Preview checks the evidence before you can confirm.</p>
          {/if}
          {#if !draft && canReview(decision)}
            <button disabled={locked || capacityBlocked} onclick={() => start(decision)}>Draft approval for {check.name}</button>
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
    <strong>{stateLabel(evidence)}</strong>
    {#if evidence.reason}<p>{readableReason(evidence.reason)}</p>{/if}
    <details><summary>Task instructions</summary><p class="task-instructions">{evidence.definition.instructions}</p></details>
    <details>
      <summary>Task version & input details</summary>
      <small>{evidence.id} · version {evidence.version}</small>
      {#if evidence.frozen}
        <p>{evidence.definition.capability.id} · generation {evidence.frozen.capability_generation}</p>
        {#each Object.entries(evidence.frozen.inputs) as [name, input] (name)}
          <p>{name} · {input.restricted ? 'Restricted input' : input.artifact_id ?? input.kind}</p>
          {#if !input.restricted && input.digest}<small>Input digest · {input.digest}</small>{/if}
        {/each}
      {/if}
    </details>
    {#each evidenceSources(evidence) as source (source.id)}
      <button class="quiet" disabled={reading} onclick={() => showEvidence(source.id)}>View source · {source.label} · {taskLabel(source.id)}</button>
    {/each}
    {#if evidence.result_restricted}
      <p>Access to this result is restricted.</p>
    {:else if evidence.result}
      <CommandResults task={evidence} />
      {#if !evidence.result.text_unavailable && evidence.result.text}
        {@const preview = resultPreview(evidence.result)}
        {@const limitNotice = modelLimitNotice(evidence.result, preview)}
        {#if limitNotice}<p class="notice warning">{limitNotice}</p>{/if}
        {#if limitNotice && !evidence.result.outputs.final_text}
          <details><summary>Response details</summary><pre>{preview.text}</pre></details>
        {:else}
          <pre>{preview.text}</pre>
        {/if}
        {#if preview.truncated}<p>Only part of this result is shown.</p>{/if}
        {#if preview.evidence}
          <details>
            <summary>Response details</summary>
            <code class="response">{preview.evidence}</code>
            {#if evidence.result.text_truncated}<p>Download the result for all response details.</p>{/if}
          </details>
        {/if}
      {/if}
      {#if Object.keys(evidence.result.outputs).length > 1}
        <p class="notice">This result has multiple outputs. The preview may show a different one. Check the named output for each requirement before approving.</p>
      {/if}
      <OutputDownloads outputs={evidence.result.outputs} disabled={reading} showIdentity ondownload={download} />
    {:else if evidence.state === 'failed' || evidence.state === 'stopped'}
      <p>This task ended without a retained result.</p>
    {:else}<p>No retained result is available yet.</p>{/if}
    <button class="quiet" disabled={reading} onclick={closeEvidence}>Close evidence</button>
  {/if}
  {#if draft}
    {@const editingReview = draft.decision.kind === 'assess' && existingReview(draft.decision.check)}
    <h3 tabindex="-1" bind:this={heading}>{preview ? 'Review' : 'Draft'} · {editingReview ? 'Edit ongoing review' : decisionLabels[draft.decision.kind]}</h3>
    {#if fromAnswer && (draft.decision.kind === 'enroll' || draft.decision.kind === 'assess')}
      {@const enrolling = draft.decision.kind === 'enroll'}
      {@const included = draft.decision.kind === 'enroll' ? draft.decision.carry.includes(fromAnswer) : draft.decision.sources.includes(fromAnswer)}
      <p class="notice" class:warning={!included}>
        {taskLabel(fromAnswer)} · {enrolling
          ? included ? 'Kept. Choose it again as evidence when you set up the review.' : 'Choose this task under Keep existing work to make it available for review.'
          : included ? 'Selected as evidence for this reviewer.' : 'This task is not among your selected evidence sources.'}
      </p>
    {/if}
    {#if draft.decision.kind === 'assess' && draft.decision.check && assessments.length}
      <p class="notice">Earlier rounds for this requirement still count. {#if direction?.checks.length}A grant recorded under this name may belong to another requirement. {/if}Preview checks the total limit.</p>
    {/if}
    {#if !canReview(draft.decision)}
      <p class="notice warning">This decision is unavailable. Your draft is retained.</p>
    {:else if preview}
      {@const decision = preview.decision}
      {@const result = preview.result}
      <p>Workflow generation {result.generation} · {session.actor_id}</p>
      {#if decision.kind === 'enroll' && review?.is_owner && review.can_assess}
        <p class="notice">{availableReviewers(session, decision.operations).length ? 'This sets the objective. Ongoing review stays off until you choose a reviewer and confirm its limits.' : 'No reviewer selected. You’ll need to guide this objective yourself.'}</p>
      {/if}
      {#if 'objective' in decision}<p>New objective · {decision.objective}</p>{/if}
      {#if decision.kind === 'enroll'}{@render operations(decision.operations)}{/if}
      {#if decision.kind === 'redirect' && decision.dissent}<p>Challenge · {taskLabel(decision.dissent)}</p>{/if}
      {#if decision.kind === 'attest'}<p>Approve · {decision.check}</p>{/if}
      {#if decision.kind === 'assess'}
        <p>Assess · {decision.check}</p>
        <p>Reviewer · {reviewerLabel(decision.reviewer)}</p>
        {#if editingReview && editingReview.source}<p class="notice warning">An existing review is still outstanding. Changing the limits does not start a second review in its place.</p>{/if}
        <p>Selected tasks share all published outputs, which can include the full model response. The reviewer also receives any challenge and the selected check’s verifier.</p>
        <p>Maximum rounds · {decision.round_limit}. Ask for help after {decision.stall_limit} {decision.stall_limit === 1 ? 'round' : 'consecutive rounds'} without progress.</p>
        {#each decision.sources as id (id)}
          <button class="connection-row" disabled={reading} onclick={(event) => showEvidence(id, event.currentTarget)}>View selected evidence · {taskLabel(id)}</button>
        {:else}<p>No additional evidence sources selected.</p>{/each}
        <p>The daemon can run reviews and accept work while you’re away. Protected approvals stay separate. The following limits on operations and effects still apply.</p>
        {@render operations(direction?.operations ?? [])}
      {:else if decision.kind === 'disable_assessment'}
        <p>End ongoing review for <strong>{decision.check}</strong>. Previous decisions and spending remain.</p>
      {:else if decision.kind === 'redirect' && ongoing.length}
        <p class="notice warning">Ongoing review continues under the new direction with the same limits. Only carried tasks and the selected challenge can remain as evidence sources. An earlier review cannot authorize new work.</p>
      {:else if decision.kind === 'attest' && ongoing.some((item) => item.check === decision.check)}
        <p>Approval ends ongoing review for this check.</p>
      {:else if decision.kind === 'amend' && ongoing.length}
        <p class="notice warning">Removing or renaming a check ends its assessment. Changing the verifier, output or required verdict also needs a fresh grant. Renaming keeps the rounds already spent.</p>
      {/if}
      <p>Reason · {decision.reason}</p>
      {#if decision.kind === 'amend' || decision.kind === 'redirect'}
        <p class="notice warning">All previous approvals reopen. Earlier evidence and decisions remain in the history.</p>
      {/if}
      <h3>Checks after this decision</h3>
      {#each result.checks as check (check.name)}<div class="obligation">{@render requirement(check)}</div>{:else}<p>No protected checks.</p>{/each}
      <h3>Permission before and after</h3>
      {#if result.additional}
        {@const other = result.additional}
        <p class="notice warning">Beyond this preview, {other.withdrawn} tasks lose permission, {other.released} gain it, {other.retained} stay permitted and {other.held} stay held. Of these, {other.outstanding} have outstanding effects. Stop requests for {other.stop_requests} more. Review the workflow pages before accepting.</p>
      {/if}
      <p>Entered work can still settle and incur charges.</p>
      <ul>
        {#each result.tasks as task (task.task)}
          <li><strong>{reviewTitle(task.task, task.version, task.title)} · {task.state}</strong>
            <small>{task.entered ? 'Entered' : task.frozen ? 'Frozen before entry' : 'Unstarted'}</small>
            <details><summary>Task details</summary>{task.task} · version {task.version}</details>
            {task.currently_permitted ? 'Permitted' : 'Held'} → {task.permitted ? 'Permitted' : 'Held'}
            {#if task.requests_stop}<strong>{task.entered ? "Stop requested. Effects may still occur." : "Stops before entry"}</strong>{/if}
            {#each task.paths as path (path.path)}<small>{path.write ? 'Write' : 'Read'} · {path.path}</small>{/each}
          </li>
        {/each}
      </ul>
      {#if result.evidence.length}
        <h3>Evidence for this decision</h3>
        {#each result.evidence as item (JSON.stringify([item.task, item.output]))}
          <button class="connection-row" disabled={reading} onclick={(event) => showEvidence(item.task, event.currentTarget)}>View {item.output} · {taskLabel(item.task)}</button>
          <details><summary>Evidence details</summary><small>Artifact · {item.artifact_id}</small>
            <small>Digest · {item.digest}</small></details>
        {/each}
      {/if}
      <p>The decision is submitted separately. Your drawing and any pause stay in place.</p>
      <div class="inspector-actions">
        <button class="quiet" disabled={locked} onclick={() => preview = undefined}>Edit decision</button>
        <button class={decision.kind === 'stop' ? 'danger' : 'primary'} disabled={locked} onclick={confirm}>{editingReview ? 'Update ongoing review' : confirmationLabels[decision.kind]}</button>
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
          <DecisionEditor {workflow} {details} {session} {reviewers} {requirements} {reviewTitle} bind:decision={draft.decision} />
          <button class="primary" type="submit" disabled={missingPermission}>Preview decision</button>
        </fieldset>
      </form>
    {/if}
    {#if !preview}<button class="quiet" disabled={locked} onclick={() => { draft = undefined; error = ''; }}>Discard decision</button>{/if}
  {:else if review && direction && !direction.stopped}
    <div class="inspector-actions">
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
    </div>
  {/if}
  {#if reading}<p role="status">Reading from the daemon…</p>{/if}
  {#if error}<p role="alert" class="notice warning">{error}</p>{/if}
</section>

<style>
  .response { display: block; white-space: pre-wrap; overflow-wrap: anywhere; }
  .review { font-size: .82rem; line-height: 1.5; margin-block: 14px; }
  .review :global(small) { display: block; color: var(--muted); overflow-wrap: anywhere; }
  .review :global(fieldset) { min-width: 0; border: 0; margin: 0 0 12px; padding: 0; }
  .review :global(legend) { font-weight: 600; margin-bottom: 8px; }
  .review :global(button) { max-width: 100%; padding: 8px 10px; white-space: normal; overflow-wrap: anywhere; font-size: .78rem; }
  .review h3[tabindex] { scroll-margin-block-start: 60px; }
  .review ul { padding-inline-start: 18px; }
  .review li { margin-bottom: 8px; }
  .objective { white-space: pre-wrap; font-size: .95rem; }
  .obligation { padding: 12px; background: #192134; border-radius: 9px; margin-block: 10px; }
</style>
