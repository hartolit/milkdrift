<script lang="ts">
  import { effectLabel } from '../lib/review';
  import { capabilityKey } from '../lib/canvas';
  import type { TaskReadDto, TaskSessionDto, WorkflowDecisionDto, WorkflowOperationDto, WorkflowReadDto } from '../lib/protocol.generated';

  let { decision = $bindable(), workflow, session, details, reviewers, requirements, reviewTitle }: {
    decision: WorkflowDecisionDto; workflow: WorkflowReadDto; session: TaskSessionDto; details: TaskReadDto[];
    reviewers: WorkflowOperationDto[]; requirements: string[];
    reviewTitle: (id: string, version: number, title: string) => string;
  } = $props();

  const operations = $derived(session.authoring.map(({ capability, generation, label, supports_tools, supports_assessment, requires_allow_writes, side_effect }) => ({
    reviewer: supports_assessment, requiresWrites: requires_allow_writes, effect: side_effect,
    key: capabilityKey(capability), label, tools: supports_tools,
    operation: { capability: capability.id, operation: capability.operation, generation, allow_tools: false, allow_writes: false },
  })));
  function sameOperation(a: WorkflowOperationDto, b: WorkflowOperationDto) {
    return a.capability === b.capability && a.operation === b.operation && a.generation === b.generation;
  }
  function toggleOperation(item: WorkflowOperationDto, checked: boolean) {
    if (decision.kind !== 'enroll') return;
    decision.operations = checked ? [...decision.operations, { ...item }] : decision.operations.filter((op) => !sameOperation(item, op));
  }
  function toggleTask(selection: string[], id: string, checked: boolean) {
    const index = selection.indexOf(id);
    if (checked && index === -1) selection.push(id);
    else if (!checked && index >= 0) selection.splice(index, 1);
  }
  const evidenceSources = $derived(workflow.tasks.filter((task) => {
    if (workflow.review?.held.includes(task.id) && workflow.review.direction?.dissent !== task.id) return false;
    const detail = details.find((entry) => entry.id === task.id && entry.version === task.version);
    return !detail?.definition.actions && !detail?.result_restricted;
  }));
  const offPageChallenge = $derived.by(() => {
    const id = workflow.review?.direction?.dissent;
    return id && !workflow.tasks.some((task) => task.id === id) ? id : null;
  });
  const challenges = $derived(workflow.tasks.filter((task) => task.state === 'completed' && task.has_result));
  const verifiers = $derived(workflow.tasks.flatMap((task) => {
    const detail = details.find((entry) => entry.id === task.id && entry.version === task.version);
    if (!detail) return [];
    const outputs = Object.entries(detail.definition.outputs).filter(([, output]) => output.required && output.media_type === 'text/plain').map(([name]) => name);
    return outputs.length ? [{ ...task, outputs }] : [];
  }));
  function addCheck() {
    if ('checks' in decision && decision.checks.length < 32) decision.checks.push({ name: '', verifier: '', output: '', positive: '', owner_approval: false });
  }
  function removeCheck(index: number) {
    if ('checks' in decision) decision.checks.splice(index, 1);
  }
</script>

{#if 'objective' in decision}
  <label>Objective<textarea rows="3" required maxlength="4096" bind:value={decision.objective}></textarea></label>
{/if}
{#if decision.kind === 'enroll'}
  {@const selected = decision.operations}
  <fieldset>
    <legend>Who can work on this objective?</legend>
    <p>Choose the models and tools you’ll need. You can’t add others to this objective later. Each task still needs its own permissions.</p>
    {#if workflow.review?.can_assess && workflow.review.is_owner}
      {#if operations.some(item => item.reviewer)}
        <p class="field-hint">For ongoing review, include a model marked “Can review”. After confirming, choose what it sees and when it stops.</p>
      {:else}
        <p class="field-hint">None of the available models can run ongoing reviews. You can still guide this work yourself.</p>
      {/if}
    {/if}
    {#each selected.filter((op) => !operations.some((item) => sameOperation(op, item.operation))) as old (JSON.stringify(old))}
      <p class="notice warning">Selection unavailable · {old.capability} · {old.operation} · generation {old.generation}</p>
      <button type="button" onclick={() => toggleOperation(old, false)}>Remove unavailable selection</button>
    {/each}
    {#each operations as item (item.key)}
      {@const op = selected.find((entry) => sameOperation(item.operation, entry))}
      <label class="checkbox-label" data-capability={item.operation.capability} data-operation={item.operation.operation}><input type="checkbox" checked={!!op} disabled={!op && selected.length >= 32}
        onchange={(event) => toggleOperation(item.operation, event.currentTarget.checked)} />
        <span>{item.label}{operations.some(other => other !== item && other.label === item.label) ? ' · ' + item.operation.capability + ' · ' + item.operation.operation : ''}
          <small>{effectLabel(item.effect)}{item.reviewer && workflow.review?.can_assess && workflow.review.is_owner ? ' · Can review' : ''}</small>
        </span>
      </label>
      {#if op}
        {#if item.requiresWrites}
          <p class={op.allow_writes ? 'field-hint' : 'notice warning'}>{item.label} {item.effect === 'unknown' ? 'has unknown external effects' : 'can make external changes'}. Allow writes for this option even without tools, or deselect it. This permission alone gives no access to files or tools.</p>
        {/if}
        {#if item.tools}<label class="checkbox-label"><input type="checkbox" bind:checked={op.allow_tools} /> Allow tools for {item.label}</label>{/if}
        {#if item.requiresWrites || item.tools || op.allow_writes}
          <label class="checkbox-label"><input type="checkbox" bind:checked={op.allow_writes} /> Allow writes for {item.label}</label>
        {/if}
        <details><summary>Operation details</summary>{item.operation.capability} · {item.operation.operation} · generation {item.operation.generation}</details>
      {/if}
    {:else}
      <p>No configured operations are available to this connection.</p>
    {/each}
  </fieldset>
{:else if decision.kind === 'redirect'}
  <label>Challenge that changed the direction
    <select bind:value={decision.dissent}>
      <option value={null}>No challenge selected</option>
      {#if decision.dissent && !challenges.some((task) => task.id === decision.dissent)}
        <option value={decision.dissent}>Outside this page · {decision.dissent}</option>
      {/if}
      {#each challenges as task (task.id)}<option value={task.id}>{reviewTitle(task.id, task.version, task.title)} · {task.id}</option>{/each}
    </select>
  </label>
{:else if decision.kind === 'assess' && workflow.review?.direction}
  {@const selection = decision}
  <p>While you’re away, the daemon can run this reviewer and accept new work within the existing permissions and budget. Protected approvals stay separate.</p>
  {#if !workflow.review.direction.checks.length && session.can_use_methods}
    <p class="field-hint">The reviewer can also start methods you offered to it in this direction. Check queued uses in Methods before confirming.</p>
  {/if}
  <label>Assess which requirement?
    <select required bind:value={selection.check}>
      <option value="">Choose what to assess</option>
      {#each requirements as check (check)}
        <option value={check}>{workflow.review.direction.checks.length ? check : 'Workflow objective'}</option>
      {/each}
    </select>
  </label>
  <label>Reviewer
    <select required bind:value={selection.reviewer}>
      <option value="">Choose a model</option>
      {#each reviewers as reviewer (reviewer.capability)}
        {@const model = operations.find((item) => sameOperation(reviewer, item.operation))}
        <option value={reviewer.capability}>{model && !operations.some(other => other !== model && other.label === model.label) ? model.label : reviewer.capability}</option>
      {/each}
    </select>
  </label>
  <p>Set a total limit of 1–32 rounds, including any already used. Ask for help after 1–8 rounds without progress, up to that total.</p>
  {#if !workflow.review.direction.checks.length}
    <p class="field-hint">For an objective, every review counts toward both limits, even when a job passes its tests. Allow one round per method and one more to review the last result.</p>
  {/if}
  <label>Maximum rounds
    <input type="number" min="1" max="32" step="1" required value={selection.round_limit || ''}
      oninput={(event) => selection.round_limit = event.currentTarget.valueAsNumber || 0} />
  </label>
  <label>Consecutive rounds without progress
    <input type="number" min="1" max={Math.min(8, selection.round_limit || 8)} step="1" required value={selection.stall_limit || ''}
      oninput={(event) => selection.stall_limit = event.currentTarget.valueAsNumber || 0} />
  </label>
{:else if decision.kind === 'disable_assessment'}
  <p>End ongoing review for <strong>{decision.check}</strong>. Already entered work can still settle and incur charges.</p>
{/if}
{#if 'carry' in decision || decision.kind === 'assess'}
  {@const selected = decision.kind === 'assess' ? decision.sources : decision.carry}
  {@const limit = decision.kind === 'assess' ? 8 : 32}
  {@const tasks = decision.kind === 'assess' ? evidenceSources : workflow.tasks}
  {@const challenge = decision.kind === 'assess' ? offPageChallenge : null}
  <fieldset>
    <legend>{decision.kind === 'assess' ? 'Evidence sources' : 'Keep existing work'} ({selected.length}/{limit})</legend>
    {#if decision.kind === 'assess'}
      <p>Each selected task shares all its published outputs, which can include the full model response and command results. Reviews wait for these tasks to settle. Any challenge and the chosen check’s verifier are included automatically.</p>
      {#if challenge}
        <label class="checkbox-label">
          <input type="checkbox" checked={selected.includes(challenge)} disabled={selected.length >= limit && !selected.includes(challenge)}
            onchange={(event) => toggleTask(selected, challenge, event.currentTarget.checked)} />
          Challenge outside this page · {challenge}
        </label>
      {/if}
    {:else}
      <p>Keep tasks and their prerequisites eligible. You’ll choose which results to share when you set up ongoing review. Unselected tasks lose permission for future work.</p>
      {#if decision.kind === 'redirect'}<p>Keep only independent work. Earlier approvals will reopen.</p>{/if}
    {/if}
    {#each tasks as task (task.id)}
      <label class="checkbox-label" data-task={task.id}>
        <input type="checkbox" checked={selected.includes(task.id)} disabled={selected.length >= limit && !selected.includes(task.id)}
          onchange={(event) => toggleTask(selected, task.id, event.currentTarget.checked)} />
        <span>{reviewTitle(task.id, task.version, task.title)} · {task.state}{#if tasks.some(other => other.id !== task.id && other.title === task.title)}<small>{task.id} · version {task.version}</small>{/if}</span>
      </label>
    {/each}
    {#each selected.filter((id) => id !== challenge && !tasks.some((task) => task.id === id)) as id (id)}
      <label class="checkbox-label"><input type="checkbox" checked onchange={() => toggleTask(selected, id, false)} />
        {workflow.tasks.some((task) => task.id === id) ? 'No longer available' : 'Outside this page'} · {id}
      </label>
    {/each}
  </fieldset>
{/if}
{#if 'checks' in decision && workflow.review?.can_amend}
  <fieldset>
    <legend>Protected checks</legend>
    {#if decision.kind === 'amend'}<p class="notice warning">This complete list replaces the existing checks. All approvals reopen, including those for unchanged checks.</p>{/if}
    {#each decision.checks as check, index (index)}
      {@const verifier = verifiers.find((task) => task.id === check.verifier)}
      <fieldset>
        <legend>Check {index + 1}</legend>
        <label>Check name<input required maxlength="128" bind:value={check.name} /></label>
        <label>Verifier task
          <select required value={check.verifier} onchange={(event) => { check.verifier = event.currentTarget.value; check.output = ''; }}>
            <option value="">Choose a task with a required text output</option>
            {#if check.verifier && !verifier}<option value={check.verifier}>Outside this selection · {check.verifier}</option>{/if}
            {#each verifiers as task (task.id)}<option value={task.id}>{reviewTitle(task.id, task.version, task.title)} · {task.id}</option>{/each}
          </select>
        </label>
        <label>Verdict output
          <select required bind:value={check.output}>
            <option value="">Choose a named output</option>
            {#if check.output && !verifier?.outputs.includes(check.output)}<option value={check.output}>{check.output}</option>{/if}
            {#each verifier?.outputs ?? [] as name (name)}<option value={name}>{name}</option>{/each}
          </select>
        </label>
        <label>Exact positive verdict<textarea required rows="2" maxlength="256" bind:value={check.positive}></textarea></label>
        <label class="checkbox-label"><input type="checkbox" bind:checked={check.owner_approval} /> Require original owner approval</label>
        <button type="button" class="quiet" onclick={() => removeCheck(index)}>Remove check {index + 1}</button>
      </fieldset>
    {/each}
    <button type="button" disabled={decision.checks.length >= 32} onclick={addCheck}>Add protected check</button>
  </fieldset>
{/if}
{#if decision.kind === 'attest'}<p>Review the evidence for <strong>{decision.check}</strong>. If preview refuses approval, check the verifier’s result and sources before trying again. Finishing is a separate decision.</p>{/if}
{#if decision.kind === 'stop'}<p>Withdraw future work and request cancellation. Entered work can still settle and incur charges.</p>{/if}
{#if decision.kind === 'finish'}<p>Ask the daemon to verify current approvals, evidence and outstanding work before closing.</p>{/if}
<label>Reason for this decision<textarea rows="3" required maxlength="1024" bind:value={decision.reason}></textarea></label>
