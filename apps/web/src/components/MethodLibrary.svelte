<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { copy } from '../lib/canvas';
  import type { ProjectCatalog } from '../lib/projects';
  import { readMethod, readUses, type LibraryState } from '../lib/methods';
  import type { MethodCommandDto, MethodDto, MethodPageDto, MethodQueuedDto, MethodReceiptDto, MethodSummaryDto, ProjectDto, TaskSessionDto } from '../lib/protocol.generated';
  import { DaemonError, type DaemonClient } from '../lib/transport';
  import MethodCommand from './MethodCommand.svelte';
  import MethodEditor from './MethodEditor.svelte';
  import MethodTasks from './MethodTasks.svelte';

  let { client, session, library = $bindable(), project, projects, onerror, onback, onworkflow }: {
    projects: ProjectCatalog;
    client: DaemonClient; session: TaskSessionDto; library: LibraryState; project?: ProjectDto;
    onerror: (failure: unknown) => void; onback: () => void; onworkflow: (id: string) => void;
  } = $props();

  let catalog = $state<MethodSummaryDto[]>([]);
  let method = $state<MethodDto>();
  let uses = $state<MethodQueuedDto[]>([]);
  let loading = $state(false);
  let error = $state('');
  let notice = $state('');
  let command = $state<MethodCommand>();
  let editor = $state<MethodEditor>();
  let operation = new AbortController();
  const locked = $derived(loading || !!library.pending);
  const stale = $derived(!!library.draft && !!library.id && method?.generation !== library.draft.generation);
  const editable = $derived(session.can_edit_methods && (!library.id || method?.can_edit));

  onMount(() => { void load(); });
  onDestroy(() => operation.abort());

  async function load(id = library.id) {
    operation.abort();
    operation = new AbortController();
    const { signal } = operation;
    loading = true;
    error = '';
    if (id !== library.id) {
      library.id = id;
      notice = '';
      method = undefined;
      uses = [];
    }
    try {
      const page = await client.request<MethodPageDto>('/v1/methods', undefined, signal);
      if (signal.aborted) return;
      catalog = page.items;
      if (!id) return;
      const current = await readMethod(client, id, signal);
      if (signal.aborted) return;
      method = current;
      if (!current.can_edit && !library.pending) library.draft = undefined;
      if (session.can_use_methods && session.can_inspect_workflows) {
        const queued = await readUses(client, 'method_id', id, signal);
        if (!signal.aborted) uses = queued.items;
      }
    } catch (failure) {
      if (signal.aborted) return;
      error = failure instanceof Error ? failure.message : 'The library could not be loaded.';
      uses = [];
      if (failure instanceof DaemonError && (failure.status === 401 || failure.code === 'daemon_identity_mismatch')) onerror(failure);
      if (failure instanceof DaemonError && (failure.status === 403 || failure.status === 404)) {
        method = undefined;
        catalog = [];
        if (!library.pending) library = { id: '', pending: null };
      }
    } finally { if (!signal.aborted) loading = false; }
  }

  function edit(source?: MethodDto) {
    notice = '';
    error = '';
    library = { id: source?.id ?? '', pending: null, draft: {
      generation: source?.generation ?? 0,
      template: source ? copy(source.template) : {
        name: '', parameters: {}, instructions: {}, tasks: [], apply_instructions: {}, calls: [], exports: {},
      },
    } };
    if (!source) {
      method = undefined;
      uses = [];
    }
  }

  function accepted(reply: MethodReceiptDto, action: MethodCommandDto) {
    const deleted = action.kind === 'delete';
    library = { id: deleted ? '' : reply.id, pending: null };
    notice = deleted ? 'Deleted the method. Existing workflow tasks stay in place.' : `Method saved at generation ${reply.generation}.`;
    method = undefined;
    uses = [];
    void load();
  }
</script>

<section class="panel method-library" aria-labelledby="library-title">
  <div class="section-heading">
    <div><p class="eyebrow">{session.daemon_name}</p><h1 id="library-title">Methods</h1></div>
    {#if session.can_inspect_workflows}<button class="quiet" onclick={onback}>Back to work</button>{/if}
  </div>
  <p>Save a procedure once. Choose <strong>Use method</strong> in a workflow to review and queue it there.</p>
  <div class="method-tools">
    <label>Saved method
      <select value={library.id} disabled={locked || !!library.draft} onchange={event => load(event.currentTarget.value)}>
        <option value="">Choose a method</option>
        {#each catalog as item (item.id)}
          <option value={item.id}>{item.name}{catalog.some(other => other.name === item.name && item.id !== other.id) ? ` · ${item.id}` : ''}</option>
        {/each}
      </select>
    </label>
    {#if session.can_edit_methods}<button disabled={locked || !!library.draft} onclick={() => edit()}>New method</button>{/if}
    <button class="quiet" disabled={locked} onclick={() => load()}>Refresh library</button>
  </div>
  {#if loading}<p role="status">Reading methods…</p>{/if}
  {#if error}<p class="notice error" role="alert">{error}</p>{/if}
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}
  {#if method}
    {@const template = method.template}
    <h2>{template.name}</h2>
    <p class="field-hint">Generation {method.generation} · Owner {method.owner}</p>
    {#if uses.length}
      <details>
        <summary>Queued uses you can inspect ({uses.length})</summary>
        {#each uses as use (use.id)}
          <div class="method-step">
            <p>{use.selection.purpose} · {use.selection.reviewer ? `Offered to ${use.selection.reviewer}` : use.selection.automatic ? 'Automatic' : 'Manual'}</p>
            {#if use.blocked}<p class="notice warning">{use.blocked}</p>{/if}
            <button onclick={() => onworkflow(use.selection.workflow_id)}>Open workflow · {use.selection.workflow_id}</button>
          </div>
        {/each}
      </details>
    {/if}
    {#if !library.draft && editable}
      <button disabled={locked} onclick={() => edit(method)}>Edit method</button>
    {/if}
    {#if stale}
      <p class="notice warning">Someone changed this method. Compare the saved content with your draft before replacing it.</p>
      <button disabled={locked || !editable} onclick={() => library.draft!.generation = method!.generation}>Keep my draft against generation {method.generation}</button>
    {/if}
    {#if !library.draft || stale}
      <div class="method-content">
        {#each Object.entries(template.parameters) as [name, kind] (name)}
          <p>Parameter · {name} · {kind === 'late_text' ? 'Can arrive after activation' : 'Needed to activate'}</p>
        {/each}
        {#each Object.entries(template.instructions) as [name, instruction] (name)}
          <p>{name} · {instruction}</p>
          <p class="field-hint">Used by {Object.keys(template.apply_instructions).filter(alias => template.apply_instructions[alias].includes(name)).join(', ') || 'no tasks'}</p>
        {/each}
        {#each template.calls as call (call.alias)}
          <p>Nested method · {catalog.find(item => item.id === call.method_id)?.name ?? call.method_id} · {call.alias}</p>
          {#each Object.entries(call.bindings) as [parameter, source] (parameter)}
            <p class="field-hint">{parameter} receives {source}</p>
          {/each}
        {/each}
        <MethodTasks tasks={template.tasks} exports={template.exports} {session} />
      </div>
    {/if}
  {/if}
  {#if library.draft && editable}
    <p class="notice warning">Saving changes future activations, including queued uses. Existing copies stay as they are.</p>
    <fieldset disabled={locked}>
      <MethodEditor bind:this={editor} {client} {session} {catalog} {project} {projects} id={library.id} bind:template={library.draft.template} {onerror} />
    </fieldset>
    <div class="form-actions">
      <button class="primary" disabled={locked || stale || !library.draft.template.name.trim() || editor?.checkingCalls()} onclick={() => command?.submit({
        kind: 'save', method_id: library.id || null, expected_generation: library.draft!.generation, template: library.draft!.template,
      })}>Save method</button>
      <button class="quiet" disabled={locked} onclick={() => { library.draft = undefined; void load(); }}>Discard method draft</button>
    </div>
  {:else if method && editable}
    <details>
      <summary>Delete method</summary>
      <p>Remove all saved and queued references before deleting this method.</p>
      <button class="danger" disabled={locked} onclick={() => command?.submit({ kind: 'delete', method_id: method!.id, expected_generation: method!.generation })}>Delete unused method</button>
    </details>
  {/if}
  <MethodCommand bind:this={command} {client} bind:pending={library.pending} {onerror}
    onaccepted={accepted} onrefused={() => load()} />
</section>
