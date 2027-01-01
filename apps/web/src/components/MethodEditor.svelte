<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { authoring, capabilityKey, copy, emptyDefinition, outputPlan } from '../lib/canvas';
  import { nameAvailable, nextName, readMethod } from '../lib/methods';
  import { hasCommandTool } from '../lib/command-results';
  import { hasWorkerCommand } from '../lib/task-input';
  import type { ProjectCatalog } from '../lib/projects';
  import type { InputBinding, MethodCallDto, MethodSummaryDto, MethodTemplateDto, NewTaskDto, ProjectDto, TaskCapabilityAuthoringDto, TaskSessionDto } from '../lib/protocol.generated';
  import { DaemonError, type DaemonClient } from '../lib/transport';
  import TaskPermissions from './TaskPermissions.svelte';
  import TaskProject from './TaskProject.svelte';
  import ExecutionDetails from './ExecutionDetails.svelte';
  import WorkerCommand from './WorkerCommand.svelte';

  let { client, session, catalog, id, project, projects, template = $bindable(), onerror }: {
    projects: ProjectCatalog;
    project?: ProjectDto;
    client: DaemonClient; session: TaskSessionDto; catalog: MethodSummaryDto[]; id: string;
    template: MethodTemplateDto; onerror: (failure: unknown) => void;
  } = $props();

  let parameter = $state('');
  let instruction = $state('');
  let child = $state('');
  let publication = $state('');
  let result = $state('');
  let error = $state('');
  let loading = $state(false);
  let children = $state<Record<string, Pick<MethodTemplateDto, 'parameters' | 'exports' | 'name'>>>({});
  const lifetime = new AbortController();
  const callCards = new SvelteMap<string, HTMLElement>();
  const names = $derived([...template.tasks, ...template.calls].map(item => item.alias));
  const outputs = $derived([
    ...template.tasks.flatMap(({ alias, definition }) => Object.keys(definition.outputs).map(output => ({
      task: alias, output, label: `${definition.title || alias} · ${output}`,
    }))),
    ...template.calls.flatMap(call => {
      const current = children[call.method_id];
      return Object.keys(current?.exports ?? {}).map(output => ({ task: call.alias, output, label: `${current.name} · ${call.alias} · ${output}` }));
    }),
  ]);

  onMount(() => { void readChildren(); });
  onDestroy(() => lifetime.abort());

  // Read only the interfaces of immediate children the person is editing.
  // Descendants and instruction application belong to the daemon preview.
  async function readChildren() {
    loading = true;
    error = '';
    children = {};
    try {
      for (const childId of new Set(template.calls.map(call => call.method_id))) {
        const { template: current } = await readMethod(client, childId, lifetime.signal);
        if (lifetime.signal.aborted) return;
        children[childId] = { parameters: current.parameters, exports: current.exports, name: current.name };
      }
    } catch (failure) {
      if (lifetime.signal.aborted) return;
      error = failure instanceof Error ? failure.message : 'Nested method unavailable.';
      if (failure instanceof DaemonError && (failure.status === 401 || failure.code === 'daemon_identity_mismatch')) onerror(failure);
    } finally { loading = false; }
  }

  function forwarded(call: MethodCallDto, name: string) {
    const source = call.bindings[name];
    return Object.hasOwn(call.bindings, name) && Object.hasOwn(template.parameters, source)
      && template.parameters[source] === children[call.method_id]?.parameters[name] ? source : '';
  }

  // Only check the choices shown by this editor. The daemon still validates
  // the complete graph against the current library when the owner saves it.
  const incomplete = $derived(template.calls.find(call => {
    const current = children[call.method_id];
    return !current || Object.keys(current.parameters).some(name => !forwarded(call, name))
      || Object.keys(call.bindings).some(name => !Object.hasOwn(current.parameters, name));
  }));
  export function checkingCalls() {
    return loading || !!incomplete;
  }

  function rememberCall(node: HTMLElement, alias: string) {
    callCards.set(alias, node);
    return { destroy: () => { callCards.delete(alias); } };
  }

  function focusCall(alias: string) {
    const card = callCards.get(alias);
    (card?.querySelector<HTMLElement>('[aria-invalid="true"], .obsolete') ?? card)?.focus();
  }

  async function addCall() {
    const alias = nextName('nested_', names);
    template.calls.push({ alias, method_id: child, bindings: {} });
    child = '';
    await readChildren();
    await tick();
    focusCall(alias);
  }

  function choose(task: NewTaskDto, choice: TaskCapabilityAuthoringDto) {
    const definition = task.definition;
    definition.capability = copy(choice.capability);
    definition.authoring_generation = choice.generation;
    // Keep an existing declaration visible for review after a generation change.
    if (!Object.keys(definition.outputs).length && choice.default_output)
      definition.outputs = outputPlan(session, definition, choice.default_output) ?? {};
  }

  const titles: Record<string, HTMLInputElement> = {};
  async function addTask() {
    const task = { alias: nextName('task_', names), definition: emptyDefinition() };
    if (session.authoring.length === 1) choose(task, session.authoring[0]);
    template.tasks.push(task);
    await tick();
    titles[task.alias]?.focus();
  }

  function inUse(alias: string, output?: string) {
    return Object.values(template.exports).some(entry => entry.task === alias && (!output || entry.output === output))
      || template.tasks.some(({ definition }) => !output && definition.dependencies.includes(alias)
        || Object.values(definition.inputs).some(input => input.kind === 'task_output' && input.task === alias && (!output || input.output === output)));
  }

  function connect(task: NewTaskDto, input: InputBinding, slot?: string) {
    const definition = task.definition;
    const name = slot ?? nextName('input_', Object.keys(definition.inputs));
    definition.inputs = { ...definition.inputs, [name]: input };
    if (input.kind === 'task_output' && !definition.dependencies.includes(input.task)) {
      definition.dependencies.push(input.task);
      definition.dependency_predicates = { ...definition.dependency_predicates, [input.task]: 'success' };
    }
  }

  function removeInput(task: NewTaskDto, name: string) {
    const definition = task.definition;
    const input = definition.inputs[name];
    delete definition.inputs[name];
    if (input.kind === 'task_output' && template.calls.some(call => call.alias === input.task)
      && !Object.values(definition.inputs).some(other => other.kind === 'task_output' && other.task === input.task)) {
      removeOrder(task, input.task);
    }
  }

  function removeOrder(task: NewTaskDto, id: string) {
    task.definition.dependencies = task.definition.dependencies.filter(item => item !== id);
    delete task.definition.dependency_predicates[id];
  }

  function inputLabel(input: InputBinding) {
    if (input.kind === 'supplied') return input.name;
    if (input.kind === 'inline') return input.value.kind === 'text' ? input.value.text : input.value.kind;
    if (input.kind === 'settled_outcome') return `Outcome · ${input.task}`;
    return outputs.find(item => item.task === input.task && item.output === input.output)?.label ?? `${input.task} · ${input.output}`;
  }
</script>

{#snippet source(task: NewTaskDto, label: string, slot?: string)}
  <label>{label}
    <select value="" onchange={event => {
      const value = event.currentTarget.value;
      const option = outputs.find(item => value === JSON.stringify([item.task, item.output]));
      if (option) connect(task, { kind: 'task_output', task: option.task, output: option.output, optional: false }, slot);
      else if (value) connect(task, { kind: 'supplied', name: value, optional: false }, slot);
      event.currentTarget.value = '';
    }}>
      <option value="">Choose a parameter or result</option>
      {#each Object.keys(template.parameters) as name (name)}
        <option value={name}>Parameter · {name}</option>
      {/each}
      {#each outputs.filter(item => item.task !== task.alias) as item (JSON.stringify([item.task, item.output]))}
        <option value={JSON.stringify([item.task, item.output])}>{item.label}</option>
      {/each}
    </select>
  </label>
{/snippet}

<label>Method name<input bind:value={template.name} maxlength="256" placeholder="Compare delivery" /></label>
<p class="field-hint">Use letters, numbers, underscores, dots or hyphens for parameter, instruction and result names.</p>
<h2>Parameters</h2>
{#each Object.keys(template.parameters) as name (name)}
  <div class="method-tools">
    <label>{name}
      <select bind:value={template.parameters[name]}>
        <option value="text">Needed to activate</option>
        <option value="late_text">Can arrive after activation</option>
      </select>
    </label>
    <button class="quiet" aria-label={`Remove parameter ${name}`} onclick={() => delete template.parameters[name]}>Remove</button>
  </div>
{/each}
<div class="method-tools">
  <label>Parameter name<input bind:value={parameter} maxlength="128" placeholder="report" /></label>
  <button disabled={!nameAvailable(template.parameters, parameter) || Object.keys(template.parameters).length >= 256}
    onclick={() => { template.parameters = { ...template.parameters, [parameter]: 'text' }; parameter = ''; }}>Add parameter</button>
</div>

<h2>Shared instructions</h2>
<p class="field-hint">Apply an instruction to one or more tasks below. A workflow check still needs separate evidence.</p>
{#each Object.keys(template.instructions) as name (name)}
  <label>{name}<textarea bind:value={template.instructions[name]} maxlength={session.input_limit_bytes} rows="2"></textarea></label>
  <button class="quiet" disabled={Object.values(template.apply_instructions).some(names => names.includes(name))}
    onclick={() => delete template.instructions[name]}>Remove instruction · {name}</button>
{/each}
<div class="method-tools">
  <label>Instruction name<input bind:value={instruction} maxlength="128" placeholder="clock-error" /></label>
  <button disabled={!nameAvailable(template.instructions, instruction) || Object.keys(template.instructions).length >= 256}
    onclick={() => { template.instructions = { ...template.instructions, [instruction]: '' }; instruction = ''; }}>Add instruction</button>
</div>

<h2>Nested methods</h2>
{#each template.calls as call (call.alias)}
  {@const current = children[call.method_id]}
  <article class="method-step" tabindex="-1" use:rememberCall={call.alias}>
    <h3>{current?.name ?? call.method_id} · {call.alias}</h3>
    {#if current}
      {#each Object.entries(current.parameters) as [name, kind] (name)}
        {@const matches = Object.keys(template.parameters).filter(key => template.parameters[key] === kind)}
        {@const selected = forwarded(call, name)}
        <div class="method-tools">
          <label>Forward to {name}
            <select value={selected} aria-invalid={!selected} onchange={event => call.bindings = { ...call.bindings, [name]: event.currentTarget.value }}>
              <option value="" disabled>Choose a matching parameter</option>
              {#each matches as key (key)}
                <option value={key}>{key}</option>
              {/each}
            </select>
          </label>
          {#if !selected && !Object.hasOwn(template.parameters, name) && Object.keys(template.parameters).length < 256}
            <button onclick={() => {
              template.parameters = { ...template.parameters, [name]: kind };
              call.bindings = { ...call.bindings, [name]: name };
            }}>Add and forward {name}</button>
          {/if}
        </div>
        {#if !selected}
          <p class="field-hint">{matches.length ? 'Select' : 'Add'} a parent parameter with the same timing · {kind === 'text' ? 'Needed to activate' : 'Can arrive after activation'}.</p>
        {/if}
      {/each}
      {#each Object.keys(call.bindings).filter(key => !Object.hasOwn(current.parameters, key)) as key (key)}
        <button class="obsolete" onclick={() => delete call.bindings[key]}>Remove obsolete binding · {key}</button>
      {/each}
    {/if}
    <button disabled={inUse(call.alias)} onclick={() => template.calls = template.calls.filter(item => item.alias !== call.alias)}>Remove nested method</button>
  </article>
{/each}
<div class="method-tools">
  <label>Nested method
    <select bind:value={child}>
      <option value="">Choose a saved method</option>
      {#each catalog.filter(item => item.id !== id) as item (item.id)}
        <option value={item.id}>{item.name} · generation {item.generation}</option>
      {/each}
    </select>
  </label>
  <button disabled={!child || loading || template.calls.length >= 256} onclick={addCall}>Add nested method</button>
  {#if template.calls.length}<button class="quiet" disabled={loading} onclick={readChildren}>Refresh nested choices</button>{/if}
</div>

<h2>Tasks</h2>
<p class="field-hint">Connect a parameter or a named result to each task that needs it. A result connection waits for success.</p>
{#each template.tasks as task, index (task.alias)}
  {@const definition = task.definition}
  {@const choice = authoring(session, definition.capability)}
  {@const availableOutputs = choice?.outputs.filter(port => port.name !== 'project_check' && !Object.hasOwn(definition.outputs, port.name)
      && (port.name !== 'command_results' || hasCommandTool(definition, project))) ?? []}
  {@const standalone = !definition.execution || definition.execution.kind === 'standalone'}
  {@const applied = Object.hasOwn(template.apply_instructions, task.alias) ? template.apply_instructions[task.alias] : []}
  <article class="method-step" aria-label={`Method task ${index + 1}`}>
    <h3>{task.alias}</h3>
    <label>Task title<input bind:this={titles[task.alias]} bind:value={definition.title} maxlength="256" /></label>
    <label>Instructions<textarea bind:value={definition.instructions} rows="3" maxlength={session.input_limit_bytes}></textarea></label>
    {#each Object.keys(template.instructions) as name (name)}
      <label class="checkbox-label"><input type="checkbox" checked={applied.includes(name)}
        onchange={event => {
          const selected = event.currentTarget.checked ? [...applied, name] : applied.filter(value => value !== name);
          if (selected.length) template.apply_instructions = { ...template.apply_instructions, [task.alias]: selected };
          else delete template.apply_instructions[task.alias];
        }} /> Apply {name}</label>
    {/each}
    <label>Model or agent
      <select value={choice?.generation === definition.authoring_generation ? capabilityKey(definition.capability) : ''}
        onchange={event => {
          const next = session.authoring.find(item => capabilityKey(item.capability) === event.currentTarget.value);
          if (next) choose(task, next);
        }}>
        <option value="" disabled>Choose an executor</option>
        {#each session.authoring as item (capabilityKey(item.capability))}
          <option value={capabilityKey(item.capability)}>{item.label} · {item.capability.id} · generation {item.generation}</option>
        {/each}
      </select>
    </label>
    {#if definition.capability.id && choice?.generation !== definition.authoring_generation}
      <p class="notice warning">Recheck the current executor and its inputs. This task selected {definition.capability.id} · generation {definition.authoring_generation}.</p>
    {/if}
    {#if hasWorkerCommand(choice)}
      <WorkerCommand {definition} limit={session.input_limit_bytes} onchange={next => task.definition = next} />
    {/if}
    {#each Object.entries(definition.inputs) as [name, input] (name)}
      <div class="method-tools">
        <span>{name} receives {inputLabel(input)}{input.kind === 'task_output' && input.optional ? ' · Optional' : ''}</span>
        <button class="quiet" onclick={() => removeInput(task, name)}>Remove input · {name}</button>
      </div>
    {/each}
    {#each choice?.inputs.filter(slot => !Object.hasOwn(definition.inputs, slot.name)) ?? [] as slot (slot.name)}
      {@render source(task, slot.label, slot.name)}
    {/each}
    {#if choice?.allows_additional_inputs && Object.keys(definition.inputs).length < 64}
      {@render source(task, 'Connect input')}
    {/if}
    {#each definition.dependencies as dependency (dependency)}
      <p class="field-hint">After {dependency} · {definition.dependency_predicates[dependency] === 'settled' ? 'settlement' : 'success'}
        {#if !Object.values(definition.inputs).some(input => 'task' in input && input.task === dependency)}
          <button class="text-action" onclick={() => removeOrder(task, dependency)}>Remove order</button>
        {/if}
      </p>
    {/each}
    {#each Object.entries(definition.outputs) as [name, output] (name)}
      <div class="method-tools">
        <span>Result · {name} · {output.required ? 'Required' : 'May be absent'} · {output.max_bytes.toLocaleString()} bytes</span>
        <button class="quiet" disabled={inUse(task.alias, name)} onclick={() => delete definition.outputs[name]}>Remove result</button>
      </div>
    {/each}
    {#if definition.outputs.command_results}
      <p class="field-hint">The last command’s output excerpt can be read by result readers and reviewers. Check for sensitive output before sharing.</p>
    {/if}
    {#if availableOutputs.length}
      <label>Declare result
        <select value="" onchange={event => {
          const next = outputPlan(session, definition, event.currentTarget.value);
          if (next) definition.outputs = next;
          else error = 'Remove unavailable results before declaring another output.';
        }}>
          <option value="">Choose an output</option>
          {#each availableOutputs as port (port.name)}
            <option value={port.name}>{port.label}</option>
          {/each}
        </select>
      </label>
      <p class="field-hint">Results share the task’s output allowance. Check the byte limits here before saving.</p>
    {/if}
    <label class="checkbox-label"><input type="checkbox" bind:checked={definition.required} /> Require this task to succeed</label>
    {#if project}
      <p class="field-hint">Use {project.name} to review task access. Each use resolves the project of its own workflow.</p>
      <TaskProject {project} {projects} {session} {definition} onchange={next => task.definition = next} />
    {:else if !standalone}
      <ExecutionDetails {definition} {session} />
      <p class="notice warning">This task needs a project. Open the library from a workflow in that project to review access.</p>
    {/if}
    {#if !standalone}
      <button onclick={() => task.definition = { ...definition, execution: { kind: 'standalone' }, tools: [], paths: [] }}>Remove project access and use without a project</button>
    {/if}
    {#if choice?.category === 'model'}
      <TaskPermissions {definition} {session} native={standalone} onchange={next => task.definition = next} onerror={message => error = message} />
    {/if}
    <button disabled={inUse(task.alias)} onclick={() => {
      delete template.apply_instructions[task.alias];
      template.tasks = template.tasks.filter(item => item.alias !== task.alias);
    }}>Remove task</button>
  </article>
{/each}
<button disabled={template.tasks.length >= 32} onclick={addTask}>Add method task</button>
<h2>Named results</h2>
{#each Object.entries(template.exports) as [name, item] (name)}
  <div class="method-tools"><span>{name} · {item.task} · {item.output}</span>
    <button class="quiet" onclick={() => delete template.exports[name]}>Remove export · {name}</button>
  </div>
{/each}
<div class="method-tools">
  <label>Result name<input bind:value={publication} maxlength="128" placeholder="review" /></label>
  <label>Result source
    <select bind:value={result}>
      <option value="">Choose a result</option>
      {#each outputs as output (JSON.stringify([output.task, output.output]))}
        <option value={JSON.stringify([output.task, output.output])}>{output.label}</option>
      {/each}
    </select>
  </label>
  <button disabled={!nameAvailable(template.exports, publication) || !result || Object.keys(template.exports).length >= 64} onclick={() => {
    const selection = outputs.find(item => JSON.stringify([item.task, item.output]) === result);
    if (selection) template.exports = { ...template.exports, [publication]: { task: selection.task, output: selection.output } };
    publication = '';
    result = '';
  }}>Export result</button>
</div>
{#if error}<p class="notice error" role="alert">{error}</p>{/if}
{#if loading && template.calls.length}
  <p role="status">Reading nested methods…</p>
{:else if incomplete}
  {@const target = incomplete.alias}
  <p class="notice warning">Check the nested inputs before saving.
    <button class="text-action" onclick={() => focusCall(target)}>Review {children[incomplete.method_id]?.name ?? 'nested method'} · {target}</button>
  </p>
{/if}
