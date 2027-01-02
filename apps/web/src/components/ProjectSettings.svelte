<script lang="ts">
  import { onDestroy } from 'svelte';
  import { SvelteURLSearchParams } from 'svelte/reactivity';
  import type { ProjectCommandDto, ProjectDirectoryPageDto, ProjectDto, ProjectReceiptDto, TaskSessionDto, WorkflowReadDto } from '../lib/protocol.generated';
  import { copy, type CanvasState } from '../lib/canvas';
  import { assistantKey, environmentKey, environmentLabel, projectDraft, toolAssistants, type ProjectCatalog, type ProjectDraft } from '../lib/projects';
  import { DaemonClient, DaemonError } from '../lib/transport';
  import ProjectChooser from './ProjectChooser.svelte';

  let { client, session, catalog, draft = $bindable(), workflow, workflowDraft, onworkflow, onview, onpage, onrefresh, onresync, onerror, onback }: {
    client: DaemonClient; session: TaskSessionDto; catalog: ProjectCatalog; draft: ProjectDraft;
    workflowDraft?: CanvasState; onworkflow: (project?: ProjectDto) => void; onview: (id: string) => void;
    workflow: WorkflowReadDto | null; onpage: (cursor?: string) => void; onrefresh: () => Promise<void>;
    onresync: () => void; onerror: (failure: unknown) => void; onback: () => void;
  } = $props();

  let directories = $state<ProjectDirectoryPageDto | null>(null);
  let trail = $state<string[]>([]);
  let error = $state('');
  let notice = $state('');
  let busy = $state(false);
  let loading = $state(false);
  const lifetime = new AbortController();
  onDestroy(() => lifetime.abort());
  const project = $derived(catalog.items.find(item => item.id === draft.id));
  const draftProject = $derived(workflowDraft?.target.kind === 'new' ? workflowDraft.target.projectId : undefined);
  const locked = $derived(busy || !!draft.pending || !session.can_manage_projects || !!draft.id && !project?.can_manage);
  const stale = $derived(!!project && draft.generation !== project.generation);
  const selected = $derived(draft.settings.environment);
  const environment = $derived(catalog.environments.find(choice => environmentKey(choice.environment) === environmentKey(selected)));
  const assistants = $derived(toolAssistants(session));
  const assistant = $derived(draft.settings.tool_assistant);
  const unavailableAssistant = $derived(assistant && !assistants.some(choice => choice.value === assistantKey(assistant)));
  const canSave = $derived(!locked && !stale && !unavailableAssistant && environment?.available
    && (selected.kind !== 'process' || draft.settings.allow_changes));

  function chooseAssistant(value: string) {
    const choice = assistants.find(item => item.value === value);
    if (choice) draft.settings.tool_assistant = choice.setting;
    else if (!value) delete draft.settings.tool_assistant;
    else return;
    draft.dirty = true;
  }

  $effect(() => {
    if (project && !draft.dirty && !draft.pending && stale) draft = projectDraft(project);
    if (project && draft.dirty && !draft.pending && !stale && draft.name === project.name
      && JSON.stringify(draft.settings) === JSON.stringify(project.settings)) draft.dirty = false;
  });

  function report(failure: unknown) {
    if (lifetime.signal.aborted) return;
    error = failure instanceof Error ? failure.message : 'The daemon request failed.';
    if (failure instanceof DaemonError && (failure.status === 401 || failure.code === 'daemon_identity_mismatch')) onerror(failure);
  }

  async function browse(parent?: string, cursor?: string) {
    if (loading) return;
    loading = true;
    error = '';
    const query = new SvelteURLSearchParams({ limit: '30' });
    if (parent) query.set('parent', parent);
    if (cursor) query.set('cursor', cursor);
    try {
      const result = await client.request<ProjectDirectoryPageDto>(`/v1/project-directories?${query}`, undefined, lifetime.signal);
      if (parent && !cursor && directories?.parent) trail = [...trail, directories.parent].slice(-32);
      directories = result;
    } catch (failure) {
      if (lifetime.signal.aborted) return;
      directories = null;
      if (failure instanceof DaemonError && failure.rejectsCursor(cursor)) onresync();
      else report(failure);
    } finally { loading = false; }
  }

  function select(id: string) {
    draft = projectDraft(catalog.items.find(item => item.id === id));
    directories = null;
    trail = [];
    error = '';
    notice = '';
  }

  async function send(mode: 'submit' | 'lookup' | 'replay') {
    const request = draft.pending;
    if (!request || busy) return;
    busy = true;
    error = '';
    notice = '';
    const { command } = request;
    try {
      const receipt = await client.request<ProjectReceiptDto>(
        mode === 'lookup' ? `/v1/project-receipts/${encodeURIComponent(request.request_id)}` : '/v1/project-commands',
        mode === 'lookup' ? undefined : request, lifetime.signal,
      );
      if (lifetime.signal.aborted || draft.pending !== request) return;
      if (receipt.request_id !== request.request_id || !receipt.project
        || 'project_id' in command && receipt.project.id !== command.project_id
        || 'settings' in command && assistantKey(receipt.project.settings.tool_assistant) !== assistantKey(command.settings.tool_assistant)
        || receipt.workflow_id !== (command.kind === 'associate' ? command.workflow_id : null)) {
        throw new Error('The reply did not confirm this project request.');
      }
      const saved = receipt.project;
      const current = command.kind === 'remove' ? projectDraft() : projectDraft(saved);
      if (command.kind === 'rename' && JSON.stringify(draft.settings) !== JSON.stringify(saved.settings)) {
        current.settings = copy(draft.settings);
        current.dirty = true;
      }
      if (command.kind === 'settings' && draft.name !== saved.name) {
        current.name = draft.name;
        current.dirty = true;
      }
      draft = current;
      directories = null;
      notice = command.kind === 'remove' ? 'Registration removed. The folder and its files remain in place.'
        : command.kind === 'associate' ? `Workflow added to ${saved.name}. Earlier tasks keep their permissions.`
        : `Saved ${saved.name} at generation ${saved.generation}.`;
      // Receipts can predate later edits or unregistration. Always fetch the current record.
      await onrefresh();
    } catch (failure) {
      if (lifetime.signal.aborted || draft.pending !== request) return;
      report(failure);
      if (failure instanceof DaemonError && failure.status < 500 && failure.code !== 'uncertain') {
        if (mode === 'submit') draft.pending = null;
        if (failure.status === 409 || failure.status === 403) await onrefresh();
      }
    } finally { busy = false; }
  }

  function submit(command: ProjectCommandDto) {
    if (locked || stale || 'project_id' in command && command.project_id !== draft.id) return;
    draft.pending = { request_id: crypto.randomUUID(), command: copy(command) };
    void send('submit');
  }
</script>

<section class="panel project-settings" aria-labelledby="project-heading">
  <div class="section-heading">
    <div><p class="eyebrow">{session.daemon_name}</p><h1 id="project-heading">Projects</h1></div>
    {#if session.can_inspect_workflows}<button class="quiet" onclick={onback}>Back to work</button>{/if}
  </div>
  <p>Group workflows around an existing folder on {session.daemon_name}. You can still use your editor and Git there.</p>
  <ProjectChooser label="Project" empty={session.can_manage_projects ? 'Attach an existing folder' : 'Choose a project'}
    value={draft.id} {catalog} {onpage} disabled={busy || loading || draft.dirty || !!draft.pending} onchange={select} />
  {#if notice}<p class="notice" role="status">{notice}</p>{/if}
  {#if project}
    {#if session.can_inspect_workflows}
      <button onclick={() => onview(project!.id)}>View workflows in {project.name}</button>
    {/if}
    <dl class="facts">
      <dt>Folder</dt><dd>{project.folder}</dd>
      <dt>Folder availability</dt><dd>{project.availability}</dd>
      <dt>Defaults</dt><dd>{environmentLabel(project.settings.environment)} · {project.settings.allow_changes ? 'Read & write' : 'Read only'} · project generation {project.generation}</dd>
      {#if project.settings.tool_assistant}
        <dt>Tool assistant</dt><dd>{project.settings.tool_assistant.capability} · generation {project.settings.tool_assistant.generation} · read only</dd>
      {/if}
      {#if project.settings.environment.kind === 'podman'}<dt>Worker folder</dt><dd><code>/project</code> on {session.daemon_name}</dd>{/if}
    </dl>
    {#if session.can_create && session.can_inspect_workflows}
      {#if draftProject || workflowDraft?.busy || workflowDraft?.pending || workflowDraft?.pendingUpload}
        {#if draftProject && draftProject !== project.id}
          <p class="field-hint">Your draft uses another project. Open the draft to change it.</p>
        {/if}
        <button onclick={() => onworkflow()}>Resume workflow draft</button>
      {:else if project.availability === 'available'}
        <button class="primary" disabled={busy || !!draft.pending || draft.dirty || stale} onclick={() => onworkflow(project)}>
          {workflowDraft ? 'Use this project in draft' : 'New workflow in this project'}
        </button>
        {#if draft.dirty && !draft.pending}
          <p class="field-hint">Save or discard your project edits before using this folder.</p>
        {/if}
      {/if}
    {/if}
    {#if stale && draft.dirty}
      <p class="notice warning">This project changed while you were editing. Check the current defaults above before using your choices.</p>
      <button disabled={locked} onclick={() => draft.generation = project!.generation}>Keep my choices for the current generation</button>
    {/if}
    {#if project.can_manage && session.can_manage_projects}
      {#if workflow?.can_edit && !workflow.project_id}
        <h2>Group this workflow</h2>
        <p>Adding “{workflow.title}” to {project.name} keeps all accepted tasks unchanged. New tasks can use the project defaults.</p>
        <button disabled={locked || stale || draft.dirty} onclick={() => submit({ kind: 'associate', project_id: draft.id, expected_generation: draft.generation!, workflow_id: workflow!.id })}>Add workflow to project</button>
      {/if}
      <h2>Project settings</h2>
      <label>Project name<input bind:value={draft.name} oninput={() => draft.dirty = true} disabled={locked} maxlength="256" /></label>
      <button disabled={locked || stale || !draft.name.trim() || draft.name === project.name} onclick={() => submit({ kind: 'rename', project_id: draft.id, expected_generation: draft.generation!, name: draft.name })}>Rename project</button>
      <p class="field-hint">Renaming changes the label for everyone and keeps the folder name. Save the name and defaults separately.</p>
    {/if}
  {:else if draft.id}
    <p class="notice warning">{catalog.loading ? 'Reading the selected project…' : 'This project is unavailable. Refresh the list or choose another registration.'}</p>
  {:else if draft.choice && !draft.choice.checked}
    <p role="status">{catalog.error ? 'Refresh project choices to check your folder again.' : 'Checking the selected folder…'}</p>
  {:else if session.can_manage_projects}
    <h2>Attach a folder</h2>
    <button disabled={locked || loading} onclick={() => { trail = []; void browse(); }}>Browse permitted folders</button>
    {#if loading}<p role="status">Reading folders…</p>{/if}
    {#if directories}
      <div class="folder-chooser">
        {#if directories.parent}
          <p>{directories.parent}</p>
          <button type="button" class="quiet" disabled={locked || loading} onclick={() => {
            const parent = trail.at(-1);
            trail = trail.slice(0, -1);
            directories = null;
            void browse(parent);
          }}>Back to folders</button>
        {/if}
        <ul>{#each directories.items as folder (folder.path)}
          <li><button type="button" class="quiet" disabled={locked || loading} onclick={() => browse(folder.path)}>{folder.name} →<small>{folder.path}</small></button>
            <button type="button" disabled={locked || loading} onclick={() => {
              const fillName = !draft.name || draft.name === draft.choice?.name;
              draft.choice = { path: folder.path, name: fillName ? folder.name : undefined, checked: true };
              if (fillName) draft.name = folder.name;
              draft.folder = folder.path;
              draft.dirty = true;
            }} aria-label={`Use ${folder.name}`}>Use</button></li>
        {:else}<li>No permitted folders on this page.</li>{/each}</ul>
        {#if directories.next_cursor}<button disabled={locked || loading} onclick={() => browse(directories!.parent ?? undefined, directories!.next_cursor!)}>Next folders</button>{/if}
      </div>
    {/if}
    <label>Existing daemon folder<input bind:value={draft.folder} oninput={() => draft.dirty = true} disabled={locked} maxlength="4096" autocomplete="off" /></label>
    <label>Project name<input bind:value={draft.name} oninput={() => draft.dirty = true} disabled={locked} maxlength="256" /></label>
  {:else if !catalog.items.length && !catalog.loading}
    <p>No projects available on this page.</p>
  {/if}

  {#if session.can_manage_projects && (!draft.id || project?.can_manage) && (!draft.choice || draft.choice.checked)}
    <label>Execution environment<select disabled={locked || !catalog.environments.length} value={environmentKey(selected)} onchange={(event) => {
      const choice = catalog.environments.find(item => environmentKey(item.environment) === event.currentTarget.value);
      if (choice?.available) { draft.settings.environment = copy(choice.environment); draft.dirty = true; }
    }}>
      {#if !environment}<option disabled value={environmentKey(selected)}>{environmentLabel(selected)} · {catalog.loading ? 'Checking availability…' : 'Unavailable'}</option>{/if}
      {#each catalog.environments as item (environmentKey(item.environment))}
        <option value={environmentKey(item.environment)} disabled={!item.available}>{environmentLabel(item.environment, item.label)}{item.available ? '' : ' · unavailable'}</option>
      {/each}
    </select></label>
    {#if catalog.environmentError}<p class="notice warning" role="alert">{catalog.environmentError}</p>
    {:else if !environment && !catalog.loading}
      <p class="notice warning">This environment generation is no longer offered. Refresh the choices or select a current environment.</p>
    {/if}
    {#each catalog.environments.filter(item => !item.available) as item (environmentKey(item.environment))}
      <p class="notice warning">{environmentLabel(item.environment, item.label)} · {item.reason ?? 'Unavailable. Ask the daemon operator to check this environment.'}</p>
    {/each}
    {#if environment?.available && environment.reason}<p class="notice">{environment.reason}</p>{/if}
    <label class="checkbox-label"><input type="checkbox" disabled={locked} bind:checked={draft.settings.allow_changes} onchange={() => draft.dirty = true} /> Allow project changes</label>
    {#if selected.kind === 'podman'}
      <p class="field-hint" role="status">The worker starts in <code>/project</code> with the whole folder on {session.daemon_name} mounted {draft.settings.allow_changes ? 'read and write' : 'read only'}. The daemon must verify the mount before execution.</p>
    {:else if selected.kind === 'process'}
      <p class="notice">Trusted host processes require permission to change files. Claims do not sandbox a process or block your editor.</p>
    {:else if !catalog.loading && !catalog.environmentError && !catalog.environments.some(item => item.environment.kind === 'podman')}
      <p class="field-hint">No Podman worker is offered for project folders on this connection.</p>
    {/if}
    {#if draft.settings.allow_changes}<p class="notice warning">Tasks using these defaults can change real files on {session.daemon_name}.</p>{/if}
    {#if assistants.length || assistant || project?.settings.tool_assistant}
      <label>Tool assistant<select disabled={locked} value={assistantKey(assistant)} aria-describedby="assistant-help"
        onchange={(event) => chooseAssistant(event.currentTarget.value)}>
        <option value="">Off</option>
        {#if assistant && unavailableAssistant}
          <option value={assistantKey(assistant)} disabled>{assistant.capability} · generation {assistant.generation} · unavailable</option>
        {/if}
        {#each assistants as choice (choice.value)}
          <option value={choice.value}>{choice.label}</option>
        {/each}
      </select></label>
      {#if unavailableAssistant}
        <p id="assistant-help" class="notice warning" role="alert">This assistant is unavailable. Choose a current model or turn it off before saving.</p>
      {:else if assistant}
        <p id="assistant-help" class="field-hint">When asked to inspect files, this model receives the goal and its instructions.
          It can read the project folder directly on {session.daemon_name}{selected.kind === 'podman' ? ', even with Podman' : ''}.
          It cannot run commands, edit files or sign off on checks.</p>
      {:else}
        <p id="assistant-help" class="field-hint">Choose a model to inspect project files when you delegate a single goal.</p>
      {/if}
    {/if}
    {#if project}
      <button class="primary" disabled={!canSave || JSON.stringify(draft.settings) === JSON.stringify(project.settings)} onclick={() => submit({ kind: 'settings', project_id: draft.id, expected_generation: draft.generation!, settings: draft.settings })}>Save project settings</button>
      <details><summary>Unregister project</summary>
        <p>Only an unused project can be unregistered. Its folder and files stay in place.</p>
        <button class="danger" disabled={locked || draft.dirty || stale} onclick={() => submit({ kind: 'remove', project_id: draft.id, expected_generation: draft.generation! })}>Unregister unused project</button>
      </details>
    {:else}
      <button class="primary" disabled={!canSave || !draft.folder || !draft.name.trim()} onclick={() => submit({ kind: 'attach', folder: draft.folder, name: draft.name, settings: draft.settings })}>Attach project</button>
    {/if}
  {/if}
  {#if draft.dirty && !draft.pending}<button class="quiet" disabled={busy} onclick={() => select(draft.id)}>Discard project draft</button>{/if}
  {#if error}<p class="notice error" role="alert">{error}</p>{/if}
  {#if draft.pending && !busy}
    <p class="notice warning">The reply is unconfirmed. Recover request <code>{draft.pending.request_id}</code> before submitting another change.</p>
    <div class="form-actions"><button onclick={() => send('lookup')}>Find project receipt</button><button onclick={() => send('replay')}>Replay exact project request</button></div>
  {/if}
  <button class="quiet" disabled={loading || busy} onclick={onrefresh}>Refresh project choices</button>
</section>
