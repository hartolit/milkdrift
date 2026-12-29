<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import { SvelteURLSearchParams } from 'svelte/reactivity';
  import ConnectionForm from './components/ConnectionForm.svelte';
  import DaemonSettings, { type RenameDraft } from './components/DaemonSettings.svelte';
  import type { StorageAction } from './components/DaemonCapacity.svelte';
  import type { RetentionAction } from './components/WorkflowRetention.svelte';
  import CanvasWorkspace from './components/CanvasWorkspace.svelte';
  import ModelsAgents from './components/ModelsAgents.svelte';
  import MethodLibrary from './components/MethodLibrary.svelte';
  import type { LibraryState } from './lib/methods';
  import ProjectSettings from './components/ProjectSettings.svelte';
  import ProjectChooser from './components/ProjectChooser.svelte';
  import { emptyCatalog, projectDraft, selectProject, type ProjectCatalog, type ProjectDraft } from './lib/projects';
  import { endpointUrl, loadProfiles, maxConnections, saveProfiles } from './lib/connections';
  import type { ConnectionProfile } from './lib/connections';
  import type { ProjectDirectoryPageDto, ProjectDto, ProjectEnvironmentPageDto, ProjectPageDto, RenameDaemonReceipt, TaskCapability, TaskSessionDto, WorkflowPageDto, WorkflowReadDto, WorkflowReceipt, WorkflowSearchMatchDto, WorkflowSummaryDto } from './lib/protocol.generated';
  import { createCanvas, hasDraft, type CanvasState as TaskDraft, type CanvasTarget as TaskDraftTarget } from './lib/canvas';
  import { DaemonClient, DaemonError } from './lib/transport';
  import { taskCountLabel, timeLabel } from './lib/presentation';

  interface Connection {
    profile: ConnectionProfile;
    client: DaemonClient;
    session: TaskSessionDto;
    rename: RenameDraft;
    storage: StorageAction;
    retention: RetentionAction;
    projects: ProjectCatalog;
    projectEdit: ProjectDraft;
    projectFilter: string;
    projectRead?: AbortController;
    library: LibraryState;
    workflows: WorkflowSummaryDto[];
    nextCursor: string | null;
    pageCursor: string | undefined;
    searchRemaining: number;
    truncated: boolean;
    search: string;
    appliedSearch: string;
    searchTarget?: { workflowId: string; taskId: string; kind: 'result' | 'task' };
    selected: WorkflowReadDto | null;
    selectedId: string;
    snapshot: AbortController;
    reading: boolean;
    pending: 'observed' | 'page' | null;
    sessionGeneration: number;
    sessionRequired: boolean;
    sessionRead?: Promise<boolean>;
    recent: WorkflowSummaryDto[];
    drafts: TaskDraft[];
    visibleDraftId: string;
    preferredCapability?: TaskCapability;
    view: 'work' | 'settings' | 'models' | 'projects' | 'methods';
    loading: boolean;
    discoveryKey: string | undefined;
    taskCursor: string | undefined;
    error: string;
    observation: string;
    lifetime: AbortController;
    observations: AbortController;
    cursor: string | undefined;
  }

  let profiles = $state(loadProfiles());
  let connections = $state<Connection[]>([]);
  let activeId = $state('');
  let connectionForm = $state(false);
  let reconnectProfile = $state<ConnectionProfile | undefined>();
  let globalError = $state('');
  let navigationOpen = $state(false);
  let savedConnectionsOpen = $state(untrack(() => profiles.length > 0));
  let navigationButton: HTMLButtonElement | undefined;
  let bootstrap: DaemonClient | undefined;
  let bootstrapGeneration = 0;
  let active = $derived(connections.find((connection) => connection.profile.id === activeId));
  const visibleDraftIndex = $derived(active?.drafts.findIndex((draft) => draft.id === active.visibleDraftId) ?? -1);
  const visibleDraft = $derived(active?.drafts[visibleDraftIndex]);
  // Only a mounted canvas needs a fixed viewport. The list and loading states scroll normally.
  const canvasActive = $derived(active?.view === 'work' && !connectionForm && visibleDraft
    && (visibleDraft.target.kind === 'new' ? !active.selectedId : active.selected?.id === visibleDraft.target.workflowId));
  const newDraft = $derived(active?.drafts.find(item => item.target.kind === 'new' && hasDraft(item)));
  const filteredProject = $derived(active?.projects.items.find(item => item.id === active?.projectFilter));
  const maxDrafts = 8;
  const searchBatch = 8;
  let workflowView: { canNavigate: () => boolean; addTask: () => Promise<void> } | undefined = $state();

  $effect(() => {
    const states = connections.flatMap((connection) => {
      const dirtyCount = connection.drafts.filter(hasDraft).length;
      return connection.drafts.map((draft) => ({ draft, blocked: dirtyCount >= maxDrafts && !hasDraft(draft) }));
    });
    untrack(() => { for (const { draft, blocked } of states) draft.capacityBlocked = blocked; });
  });

  function mayLeaveWork() {
    return active?.view !== 'work' || connectionForm || !active?.selected || !workflowView || workflowView.canNavigate();
  }

  function hasUnsentWork(connection: Connection) {
    const { drafts, rename, storage, retention, projectEdit } = connection;
    return drafts.some(hasDraft) || rename.dirty || !!rename.pending
      || projectEdit.dirty || !!projectEdit.pending
      || !!connection.library.draft || !!connection.library.pending
      || (storage && storage.step !== 'accepted')
      || (retention && retention.step !== 'accepted' && (retention.step !== 'edit' || retention.dirty));
  }

  function confirmDeparture(connection: Connection, action = 'Disconnect from') {
    return !hasUnsentWork(connection) || window.confirm(
      `${action} ${connection.session.daemon_name}? This clears unsent drafts and unconfirmed requests from this browser. Work already accepted by the daemon continues.`,
    );
  }

  $effect(() => {
    if (!connections.some(hasUnsentWork)) return;
    function warn(event: BeforeUnloadEvent) {
      event.preventDefault();
      event.returnValue = true;
    }
    window.addEventListener('beforeunload', warn);
    return () => window.removeEventListener('beforeunload', warn);
  });

  interface Location { connection: string; daemon: string; workflow: string; view: Connection['view']; draft: string }
  function rememberLocation(replace = false) {
    const location: Location | null = active ? { connection: active.profile.id, daemon: active.session.daemon_id, workflow: active.selectedId, view: active.view, draft: active.visibleDraftId } : null;
    window.history[replace ? 'replaceState' : 'pushState']({ milkdrift: location }, '');
  }

  function restoreLocation(event: PopStateEvent) {
    const location = event.state?.milkdrift as Location | undefined;
    if (!mayLeaveWork()) { rememberLocation(true); return; }
    if (!location || typeof location.connection !== 'string') { closeConnectionForm(); activeId = ''; return; }
    closeConnectionForm();
    const connection = connections.find((item) => item.profile.id === location.connection && item.session.daemon_id === location.daemon);
    if (!connection) {
      const profile = profiles.find((item) => item.id === location.connection && item.daemonId === location.daemon);
      activeId = '';
      if (profile) { reconnectProfile = profile; connectionForm = true; }
      return;
    }
    activeId = connection.profile.id;
    if (location.view === 'projects' && connection.session.can_inspect_projects) {
      showProjects(false);
      return;
    }
    if (location.view === 'methods' && (connection.session.can_use_methods || connection.session.can_edit_methods)) {
      showMethods(false);
      return;
    }
    if (!connection.session.can_inspect_workflows) {
      connection.view = 'settings';
      rememberLocation(true);
      closeNavigation();
      return;
    }
    connection.view = location.view === 'settings' || location.view === 'models' ? location.view : 'work';
    void selectWorkflow(connection, location.workflow || '', { history: 'skip', draftId: location.draft });
    closeNavigation();
  }
  onMount(() => {
    window.addEventListener('popstate', restoreLocation);
    return () => window.removeEventListener('popstate', restoreLocation);
  });

  function dismissNavigation(event: KeyboardEvent) {
    if (!navigationOpen || event.key !== 'Escape' || event.defaultPrevented || !navigationButton?.getClientRects().length) return;
    if (!(event.target instanceof Element) || event.target instanceof HTMLSelectElement) return;
    if (event.target !== navigationButton && !event.target.closest('#daemon-navigation')) return;
    event.preventDefault();
    closeNavigation();
  }

  function closeNavigation() {
    if (navigationOpen) {
      navigationOpen = false;
      navigationButton?.focus();
    }
  }

  function showWorkflows() {
    if (!mayLeaveWork()) return;
    closeConnectionForm();
    if (active) void selectWorkflow(active, '');
    closeNavigation();
  }

  function showSettings() {
    if (!mayLeaveWork()) return;
    closeConnectionForm();
    if (active) { active.view = 'settings'; rememberLocation(); }
    closeNavigation();
  }

  function showModels() {
    closeConnectionForm();
    if (active) { active.view = 'models'; rememberLocation(); }
    closeNavigation();
  }

  function showProjects(history = true) {
    if (!mayLeaveWork() || !active?.session.can_inspect_projects) return;
    closeConnectionForm();
    active.view = 'projects';
    if (history) rememberLocation();
    closeNavigation();
    void readProjects(active, active.projects.cursor);
  }

  function showMethods(history = true) {
    if (!mayLeaveWork() || !active || !(active.session.can_use_methods || active.session.can_edit_methods)) return;
    closeConnectionForm();
    active.view = 'methods';
    if (history) rememberLocation();
    closeNavigation();
  }

  function fail(connection: Connection, failure: unknown) {
    if (connection.lifetime.signal.aborted) return;
    if (failure instanceof Error && failure.name === 'AbortError') return;
    const message = failure instanceof Error ? failure.message : 'The daemon request failed.';
    if (failure instanceof DaemonError && (failure.authorizationLost || failure.code === 'daemon_identity_mismatch')) {
      disconnect(connection);
      globalError = failure.code === 'daemon_identity_mismatch'
        ? `${connection.profile.cachedName}: This address now connects to a different daemon. Forget this saved connection, check the address, then connect afresh.`
        : `${connection.profile.cachedName}: ${message} Authenticate again to read permitted work.`;
    } else connection.error = message;
  }

  function disconnect(connection: Connection) {
    connection.lifetime.abort();
    connection.projectRead?.abort();
    connection.client.disconnect();
    connection.storage = null;
    connection.retention = null;
    disposeWork(connection);
    connection.cursor = undefined;
    connections = connections.filter((item) => item.profile.id !== connection.profile.id);
    if (activeId === connection.profile.id) activeId = '';
  }

  function disposeWork(connection: Connection) {
    cancelSnapshot(connection);
    for (const draft of connection.drafts) draft.disposed = true;
    connection.drafts = [];
    connection.visibleDraftId = '';
    connection.preferredCapability = undefined;
    connection.recent = [];
    connection.workflows = [];
    connection.discoveryKey = undefined;
    connection.selected = null;
    connection.selectedId = '';
    connection.search = '';
    connection.appliedSearch = '';
    connection.searchTarget = undefined;
    connection.nextCursor = null;
    connection.pageCursor = undefined;
    connection.taskCursor = undefined;
    connection.truncated = false;
    connection.loading = false;
  }

  function cacheName(connection: Connection, name: string) {
    if (connection.profile.cachedName === name) return;
    connection.profile.cachedName = name;
    profiles = profiles.map((profile) => profile.id === connection.profile.id ? { ...profile, cachedName: name } : profile);
    try { saveProfiles(profiles); }
    catch { globalError = 'The current daemon name is shown, but this browser could not save its connection cache. Reconnect to read the latest name next time.'; }
  }

  function renamed(connection: Connection, receipt: RenameDaemonReceipt) {
    if (connection.lifetime.signal.aborted || receipt.daemon_id !== connection.session.daemon_id || receipt.generation < connection.session.daemon_name_generation) return;
    connection.session.daemon_name = receipt.name;
    connection.session.daemon_name_generation = receipt.generation;
    cacheName(connection, receipt.name);
  }

  function refreshSession(connection: Connection, signal?: AbortSignal) {
    const read = readSession(connection, signal);
    connection.sessionRead = read;
    if (signal) return read;
    // A live hint started a newer check. A manual refresh can confirm only
    // the session that actually supplies the displayed data.
    return read.then(accepted => {
      if (connection.lifetime.signal.aborted) return false;
      return connection.sessionRead ?? accepted;
    });
  }

  async function readSession(connection: Connection, signal?: AbortSignal) {
    const generation = ++connection.sessionGeneration;
    try {
      const session = await connection.client.request<TaskSessionDto>('/v1/session', undefined, signal);
      if (signal?.aborted || connection.lifetime.signal.aborted || generation !== connection.sessionGeneration) return false;
      if (session.daemon_id !== connection.profile.daemonId) {
        fail(connection, new DaemonError('daemon_identity_mismatch', 'This address now connects to a different daemon.', 409));
        return false;
      }
      if (session.actor_id !== connection.session.actor_id) {
        fail(connection, new DaemonError('unauthorized', 'The signed-in actor changed.', 401));
        return false;
      }
      if (!session.host_capacity?.can_increase) connection.storage = null;
      if (!session.host_capacity?.can_manage_retention) connection.retention = null;
      if (!session.can_rename_daemon) connection.rename = { name: session.daemon_name, pending: null, dirty: false };
      const scopeChanged = sessionScope(session) !== sessionScope(connection.session);
      if (!session.can_edit_methods && connection.session.can_edit_methods) {
        connection.library = { id: '', pending: null };
      }
      if (!session.can_use_methods && connection.session.can_use_methods) {
        for (const draft of connection.drafts) {
          draft.methodDraft = undefined;
          draft.pendingMethod = null;
        }
      }
      if (connection.view === 'methods' && !session.can_edit_methods && !session.can_use_methods) {
        connection.view = session.can_inspect_workflows ? 'work' : 'settings';
      }
      if (!session.can_inspect_projects || !session.can_manage_projects && connection.session.can_manage_projects) {
        connection.projectRead?.abort();
        connection.projects = emptyCatalog();
        connection.projectFilter = '';
        connection.projectEdit = projectDraft();
        if (connection.view === 'projects') connection.view = session.can_inspect_workflows ? 'work' : 'settings';
      }
      if (!session.can_inspect_workflows) connection.error = '';
      if (!session.can_inspect_workflows && connection.session.can_inspect_workflows) {
        disposeWork(connection);
        connection.view = 'settings';
        if (connection === active) rememberLocation(true);
      }
      const name = session.daemon_name_generation >= connection.session.daemon_name_generation
        ? session : connection.session;
      connection.session = { ...session, daemon_name: name.daemon_name, daemon_name_generation: name.daemon_name_generation };
      if (signal) connection.sessionRequired = false;
      cacheName(connection, connection.session.daemon_name);
      if (scopeChanged) {
        if (session.can_inspect_workflows) resync(connection, 'page');
        else invalidateReads(connection, 'page');
      }
      return true;
    } catch (failure) {
      if (!signal?.aborted && generation === connection.sessionGeneration) fail(connection, failure);
      return false;
    }
  }

  function sessionScope(session: TaskSessionDto) {
    return JSON.stringify([session.can_inspect_workflows, session.can_create, session.capabilities, session.authoring, session.filesystem_roots,
      session.can_inspect_projects, session.can_manage_projects, session.can_use_methods, session.can_edit_methods]);
  }

  function cancelSnapshot(connection: Connection) {
    connection.snapshot.abort();
    connection.snapshot = new AbortController();
    connection.reading = false;
    connection.pending = null;
    connection.loading = false;
    connection.searchRemaining = 0;
  }

  function invalidateReads(connection: Connection, mode: 'observed' | 'page' = 'observed') {
    // A changed grant can leave the visible session fields unchanged. Hide
    // scoped views until a new identity check succeeds, including on retry.
    connection.sessionRequired = mode === 'observed';
    connection.sessionGeneration++;
    connection.projectRead?.abort();
    connection.projects = emptyCatalog();
    if (connection.projectEdit.choice) connection.projectEdit.choice.checked = false;
    connection.recent = [];
    if (connection.workflows.length) {
      connection.discoveryKey = undefined;
      connection.workflows = [];
    }
    connection.selected = null;
    for (const draft of connection.drafts) draft.details = [];
  }

  function resync(connection: Connection, mode: 'observed' | 'page' = 'observed') {
    cancelSnapshot(connection);
    connection.observations.abort();
    connection.observations = new AbortController();
    connection.cursor = undefined;
    connection.pageCursor = undefined;
    connection.taskCursor = undefined;
    connection.nextCursor = null;
    connection.truncated = false;
    connection.discoveryKey = undefined;
    invalidateReads(connection, mode);
    void refresh(connection, mode);
  }

  // Finish the visible read even under a burst of hints. Keep just one rerun,
  // including a session check if any of the hints came from the live stream.
  async function refresh(connection: Connection, mode: 'observed' | 'page' = 'page'): Promise<void> {
    if (connection.lifetime.signal.aborted) return;
    if (connection.reading) {
      if (connection.pending !== 'observed') connection.pending = mode;
      return;
    }
    const { signal } = connection.snapshot;
    connection.reading = true;
    try {
      if ((mode === 'observed' || connection.sessionRequired) && !await refreshSession(connection, signal)) return;
      if (signal.aborted) return;
      if (connection.session.can_inspect_workflows) await readPage(connection, signal);
      if (!signal.aborted && connection.session.can_inspect_projects && !connection.projects.loading) await readProjects(connection, connection.projects.cursor);
    } finally {
      if (!signal.aborted) {
        connection.reading = false;
        const pending = connection.pending;
        connection.pending = null;
        // A first live hint invalidates the reply in flight. Finish the
        // explicit search under the checked session before returning focus.
        if (pending && connection.searchRemaining) await refresh(connection, pending);
        else if (pending) void refresh(connection, pending);
        else if (connection.searchRemaining) {
          // A failed access check leaves no read to finish this search.
          connection.searchRemaining = 0;
          connection.loading = false;
        }
      }
    }
  }

  async function readProjects(connection: Connection, cursor?: string): Promise<void> {
    if (!connection.session.can_inspect_projects || connection.lifetime.signal.aborted) return;
    if (connection.sessionRequired) return refresh(connection, 'observed');
    connection.projectRead?.abort();
    connection.projectRead = new AbortController();
    const { signal } = connection.projectRead;
    connection.projects.loading = true;
    let readingPage = true;
    try {
      const query = new SvelteURLSearchParams({ limit: '30' });
      if (cursor) query.set('cursor', cursor);
      const page = await connection.client.request<ProjectPageDto>(`/v1/projects?${query}`, undefined, signal);
      if (signal.aborted) return;
      readingPage = false;
      // Keep the current selection visible even if it is outside this catalog page.
      // A new draft can be resumed directly from the list without reopening the catalog.
      const drawing = connection.drafts.find(item => item.target.kind === 'new');
      const pins = [connection.projectEdit.id, connection.selected?.project_id,
        drawing?.target.kind === 'new' ? drawing.target.projectId : null,
        connection.projectFilter === 'unassociated' ? null : connection.projectFilter];
      const items = [...page.items];
      for (const id of pins) {
        if (!id || items.some(item => item.id === id)) continue;
        try {
          const project = await connection.client.request<ProjectDto>(`/v1/projects/${encodeURIComponent(id)}`, undefined, signal);
          if (signal.aborted) return;
          if (project.id === id) items.push(project);
        } catch (failure) {
          if (!(failure instanceof DaemonError && (failure.status === 403 || failure.status === 404))) throw failure;
        }
      }
      if (signal.aborted) return;
      // Share one scoped offer list across the project editor, task drafts and method tasks.
      // Revoking these choices must leave the visible project registrations readable.
      const catalog = { ...emptyCatalog(), ...page, items, cursor };
      const draft = connection.projectEdit;
      const choice = draft.choice;
      // Session roots can be empty even when folder browsing is permitted.
      // Confirm the exact selection before restoring the copied name and path.
      if (choice && !choice.checked) {
        const query = new SvelteURLSearchParams({ parent: choice.path, limit: '1' });
        try {
          const result = await connection.client.request<ProjectDirectoryPageDto>(`/v1/project-directories?${query}`, undefined, signal);
          if (signal.aborted) return;
          if (result.parent !== choice.path) throw new Error('The daemon did not confirm the selected folder.');
          choice.checked = true;
        } catch (failure) {
          if (signal.aborted) return;
          if (failure instanceof DaemonError && (failure.status === 401 || failure.code === 'daemon_identity_mismatch')) throw failure;
          if (failure instanceof DaemonError && [400, 403, 404].includes(failure.status)) {
            if (draft.folder === choice.path) draft.folder = '';
            if (draft.name === choice.name) draft.name = '';
            draft.choice = undefined;
            catalog.error = 'The selected folder could not be verified. Choose a permitted folder again.';
          } else catalog.error = 'The daemon could not confirm the selected folder.';
        }
      }
      if (items.length || connection.view === 'projects' && connection.session.can_manage_projects) {
        try {
          const choices = await connection.client.request<ProjectEnvironmentPageDto>('/v1/project-environments', undefined, signal);
          catalog.environments = choices.items;
        } catch (failure) {
          if (failure instanceof DaemonError && (failure.status === 401 || failure.code === 'daemon_identity_mismatch')) throw failure;
          catalog.environmentError = failure instanceof Error ? failure.message : 'Project environments are unavailable.';
        }
        if (signal.aborted) return;
      }
      connection.projects = catalog;
      if (draft === connection.projectEdit && draft.id && !draft.pending) {
        const current = items.find(item => item.id === draft.id);
        if (!current || draft.dirty && !current.can_manage) connection.projectEdit = projectDraft(current);
      }
    } catch (failure) {
      if (signal.aborted) return;
      connection.projects = emptyCatalog();
      if (readingPage && failure instanceof DaemonError && failure.rejectsCursor(cursor)) return resync(connection);
      if (failure instanceof DaemonError && failure.status === 403) connection.projectEdit = projectDraft();
      else if (failure instanceof DaemonError && (failure.status === 401 || failure.code === 'daemon_identity_mismatch')) fail(connection, failure);
      connection.projects.error = failure instanceof Error ? failure.message : 'Project choices are unavailable.';
    }
  }

  function filterProjects(connection: Connection, id: string, fromProjects = false) {
    cancelSnapshot(connection);
    connection.projectFilter = id;
    connection.pageCursor = undefined;
    connection.recent = [];
    if (fromProjects) {
      connection.search = connection.appliedSearch = '';
      void selectWorkflow(connection, '');
      return;
    }
    void refresh(connection);
  }

  async function refreshProjects(connection: Connection) {
    const reading = readProjects(connection, connection.projects.cursor);
    const signal = connection.projectRead?.signal;
    await reading;
    if (signal?.aborted) return;
    if (connection.projectFilter && connection.projectFilter !== 'unassociated'
      && !connection.projects.items.some(item => item.id === connection.projectFilter)) {
      connection.projectFilter = '';
      connection.pageCursor = undefined;
    }
    if (connection.session.can_inspect_workflows) {
      cancelSnapshot(connection);
      await refresh(connection);
    }
  }

  function discoveryFailure(connection: Connection, failure: unknown) {
    if (failure instanceof DaemonError && failure.status === 403) {
      disposeWork(connection);
      connection.error = failure.message;
    } else fail(connection, failure);
  }

  async function readPage(connection: Connection, signal: AbortSignal) {
    if (connection.selectedId) {
      // Repeating a hidden content search on every event can delay the visible
      // task until after it has already finished. Keep the query for return.
      connection.loading = false;
      connection.error = '';
      await Promise.all([readSelection(connection, signal), refreshRecent(connection, signal)]);
      return;
    }
    let pageCursor = connection.searchRemaining ? connection.nextCursor : connection.pageCursor;
    const query = new SvelteURLSearchParams({ limit: '50', search: connection.appliedSearch });
    if (connection.projectFilter === 'unassociated') query.set('earlier', 'true');
    else if (connection.projectFilter) query.set('project_id', connection.projectFilter);
    if (pageCursor) query.set('cursor', pageCursor);
    // Stream replay refreshes the same snapshot repeatedly. Keep an already loaded empty result
    // visible; only a different search/page or the initial read needs the loading placeholder.
    connection.loading = connection.discoveryKey !== query.toString();
    if (connection.loading && !connection.searchRemaining) {
      connection.nextCursor = null;
      connection.workflows = [];
      connection.truncated = false;
    }
    try {
      // Only an explicit search or continuation may cross empty windows.
      // Publish each checked cursor so cancellation leaves a way to resume.
      for (;;) {
        const page = await connection.client.request<WorkflowPageDto>(`/v1/workflows?${query}`, undefined, signal);
        if (signal.aborted || connection.sessionRequired) return;
        connection.workflows = page.items;
        connection.pageCursor = pageCursor ?? undefined;
        connection.nextCursor = page.next_cursor;
        connection.truncated = page.truncated;
        connection.discoveryKey = query.toString();
        if (connection.searchRemaining) connection.searchRemaining--;
        if (!connection.searchRemaining || page.items.length || !page.next_cursor
          || connection !== active || connection.view !== 'work' || connectionForm) break;
        pageCursor = page.next_cursor;
        query.set('cursor', pageCursor);
      }
      connection.searchRemaining = 0;
      connection.loading = false;
      connection.error = '';
      if (!pageCursor && !connection.appliedSearch) updateRecent(connection, connection.workflows);
      else await refreshRecent(connection, signal);
    } catch (failure) {
      if (signal.aborted || connection.sessionRequired) return;
      if (failure instanceof DaemonError && failure.rejectsCursor(pageCursor)) resync(connection);
      else discoveryFailure(connection, failure);
    } finally {
      if (!signal.aborted && !connection.sessionRequired) {
        connection.searchRemaining = 0;
        connection.loading = false;
      }
    }
  }

  async function refreshRecent(connection: Connection, signal: AbortSignal) {
    try {
      const page = await connection.client.request<WorkflowPageDto>('/v1/workflows?limit=8&search=', undefined, signal);
      if (!signal.aborted && !connection.sessionRequired) updateRecent(connection, page.items);
    } catch (failure) { if (!signal.aborted && !connection.sessionRequired) discoveryFailure(connection, failure); }
  }

  function updateRecent(connection: Connection, items: WorkflowSummaryDto[]) {
    // Discovery has its own stable page order. Keep recently visited work ahead of page suggestions.
    const updated = connection.recent.map((item) => items.find((candidate) => candidate.id === item.id
      && candidate.generation >= item.generation && candidate.updated_at >= item.updated_at) ?? item);
    connection.recent = [...updated, ...items.filter((item) => !updated.some((known) => known.id === item.id))].slice(0, 8);
  }

  async function observe(connection: Connection) {
    const lifetime = connection.lifetime.signal;
    while (!lifetime.aborted) {
      const { cursor } = connection;
      let firstWithoutCursor = !cursor;
      const signal = AbortSignal.any([lifetime, connection.observations.signal]);
      try {
        connection.observation = 'Connecting live updates';
        await connection.client.stream('/v1/workflows/stream', (event) => {
          if (signal.aborted) return;
          connection.observation = 'Live updates';
          if (event.event === 'resync_required') {
            resync(connection);
          } else if (event.event === 'workflow_changed') {
            // Without a cursor the daemon cannot compare grants. Reads before
            // this first hint may include answers or whole workflows the
            // viewer can no longer see. Keep the query and recheck its page.
            if (firstWithoutCursor) {
              firstWithoutCursor = false;
              if (connection.selectedId) cancelSnapshot(connection);
              invalidateReads(connection);
            }
            if (event.id) connection.cursor = event.id;
            void refresh(connection, 'observed');
          } else if (event.event === 'forbidden') {
            fail(connection, new DaemonError('unauthorized', 'Observation authority changed.', 403));
          }
        }, signal, cursor);
      } catch (failure) {
        if (!signal.aborted) {
          if (failure instanceof DaemonError && failure.rejectsCursor(cursor)) resync(connection);
          else fail(connection, failure);
        }
      }
      if (lifetime.aborted) return;
      connection.observation = signal.aborted ? 'Refreshing snapshot' : 'Reconnecting live updates';
      await new Promise<void>((resolve) => {
        const timer = window.setTimeout(finish, 1500);
        function finish() { window.clearTimeout(timer); lifetime.removeEventListener('abort', finish); resolve(); }
        lifetime.addEventListener('abort', finish, { once: true });
      });
    }
  }

  function cancelBootstrap() {
    bootstrapGeneration++;
    bootstrap?.disconnect();
    bootstrap = undefined;
  }

  function closeConnectionForm() { cancelBootstrap(); connectionForm = false; }

  async function connect(details: { endpoint: string; token: string }) {
    const endpoint = endpointUrl(details.endpoint);
    // Reuse a disconnected pin even when someone types its address again.
    // Live sessions at the same endpoint keep their own credentials and drafts.
    const previous = reconnectProfile ?? profiles.find(profile => profile.endpoint === endpoint
      && !connections.some(item => item.profile.id === profile.id));
    if (!previous && profiles.length >= maxConnections) throw new Error(`At most ${maxConnections} connections can be saved. Forget a connection before adding another.`);
    cancelBootstrap();
    const generation = bootstrapGeneration;
    const client = new DaemonClient(endpoint, details.token);
    bootstrap = client;
    if (previous) {
      const live = connections.find((item) => item.profile.id === previous.id);
      if (live && !confirmDeparture(live)) { cancelBootstrap(); return; }
      if (live) disconnect(live);
    }
    try {
      const session = await client.request<TaskSessionDto>('/v1/session');
      if (generation !== bootstrapGeneration) return;
      if (previous && session.daemon_id !== previous.daemonId) throw new Error('This address now connects to a different daemon. Forget this saved connection, check the address, then connect afresh. Your previous work has not been transferred.');
      client.bindIdentity(session.daemon_id);
      const profile = { id: previous?.id ?? crypto.randomUUID(), cachedName: session.daemon_name, endpoint, daemonId: session.daemon_id };
      profiles = [...profiles.filter((item) => item.id !== profile.id), profile];
      try { saveProfiles(profiles); } catch { globalError = 'This browser could not save the connection cache. The authenticated connection and current daemon name still work for this session.'; }
      const connection: Connection = {
        profile, client, session, rename: { name: session.daemon_name, dirty: false, pending: null }, storage: null, retention: null,
        projects: emptyCatalog(), projectFilter: '', projectEdit: projectDraft(),
        library: { id: '', pending: null },
        workflows: [], nextCursor: null, pageCursor: undefined, searchRemaining: 0, truncated: false, search: '', appliedSearch: '', selected: null, taskCursor: undefined,
        selectedId: '', sessionGeneration: 0, sessionRequired: false, recent: [], drafts: [], visibleDraftId: '', view: session.can_inspect_workflows ? 'work' : 'settings', loading: session.can_inspect_workflows, discoveryKey: undefined,
        error: '', observation: 'Connecting live updates', lifetime: new AbortController(), observations: new AbortController(), cursor: undefined,
        snapshot: new AbortController(), reading: false, pending: null,
      };
      connections = [...connections, connection];
      activeId = profile.id;
      connectionForm = false;
      savedConnectionsOpen = false;
      bootstrap = undefined;
      // Read and update through the reactive connection proxy after insertion.
      const installed = connections.find((item) => item.profile.id === profile.id)!;
      const restored = window.history.state?.milkdrift as Location | undefined;
      if (session.can_inspect_workflows && restored?.connection === profile.id && restored.daemon === session.daemon_id) {
        installed.view = (restored.view === 'projects' && !session.can_inspect_projects)
          || (restored.view === 'methods' && !session.can_use_methods && !session.can_edit_methods) ? 'work' : restored.view;
        installed.selectedId = restored.workflow;
      }
      rememberLocation();
      void observe(installed);
      await refresh(installed);
    } catch (failure) { client.disconnect(); throw failure; }
  }

  function choose(profile: ConnectionProfile) {
    if (profile.id !== activeId && !mayLeaveWork()) return;
    cancelBootstrap();
    globalError = '';
    const live = connections.find((item) => item.profile.id === profile.id);
    if (live) { activeId = profile.id; connectionForm = false; rememberLocation(); }
    else { reconnectProfile = profile; connectionForm = true; }
    closeNavigation();
  }

  function addConnection() { if (!mayLeaveWork()) return; cancelBootstrap(); reconnectProfile = undefined; connectionForm = true; globalError = ''; closeNavigation(); }

  function forget(profile: ConnectionProfile) {
    const live = connections.find((connection) => connection.profile.id === profile.id);
    if (live && !confirmDeparture(live, 'Forget')) return;
    if (reconnectProfile?.id === profile.id) cancelBootstrap();
    if (live) disconnect(live);
    profiles = profiles.filter((item) => item.id !== profile.id);
    if (reconnectProfile?.id === profile.id) { reconnectProfile = undefined; connectionForm = false; }
    try { saveProfiles(profiles); } catch { globalError = 'This browser could not remove the saved connection. It may reappear after reloading; clear this site’s saved data to forget it permanently.'; }
  }

  async function readSelection(connection: Connection, signal: AbortSignal) {
    const id = connection.selectedId;
    try {
      const suffix = connection.taskCursor ? `?cursor=${encodeURIComponent(connection.taskCursor)}` : '';
      const selected = await connection.client.request<WorkflowReadDto>(`/v1/workflows/${encodeURIComponent(id)}${suffix}`, undefined, signal);
      if (signal.aborted || selected.id !== id || connection.selectedId !== id) return;
      if (connection.selected && (selected.generation < connection.selected.generation || selected.updated_at < connection.selected.updated_at)) return;
      const visiting = connection.selected?.id !== id;
      connection.selected = selected;
      if (connection.view === 'work' && !connection.visibleDraftId) {
        const canvas = ensureCanvas(connection, { kind: 'existing', workflowId: selected.id, title: selected.title, generation: selected.generation });
        if (canvas) connection.visibleDraftId = canvas.id;
      }
      const target = connection.searchTarget;
      if (target?.workflowId === id && selected.tasks.length === selected.task_count
        && !selected.tasks.some(task => task.id === target.taskId)) {
        connection.searchTarget = undefined;
        const canvas = connection.drafts.find(item => item.id === connection.visibleDraftId);
        if (canvas) canvas.error = 'The matching task is no longer available. Return to All workflows to search again.';
      }
      const { title, description, generation: revision, state, created_at, updated_at, task_count, expired_tasks } = selected;
      const summary: WorkflowSummaryDto = { id: selected.id, project_id: selected.project_id, title, description, generation: revision, state, created_at, updated_at, task_count, expired_tasks };
      connection.recent = visiting
        ? [summary, ...connection.recent.filter((item) => item.id !== id)].slice(0, 8)
        : connection.recent.map((item) => item.id === id ? summary : item);
    }
    catch (failure) {
      if (signal.aborted) return;
      if (failure instanceof DaemonError && failure.rejectsCursor(connection.taskCursor)) resync(connection);
      else if (failure instanceof DaemonError && (failure.status === 403 || failure.status === 404)) {
        cancelSnapshot(connection);
        connection.drafts = connection.drafts.filter((draft) => {
          if (draft.target.kind !== 'existing' || draft.target.workflowId !== id) return true;
          draft.disposed = true;
          return false;
        });
        connection.visibleDraftId = '';
        connection.searchTarget = undefined;
        connection.selected = null;
        connection.selectedId = '';
        connection.taskCursor = undefined;
        connection.recent = connection.recent.filter(item => item.id !== id);
        connection.workflows = connection.workflows.filter(item => item.id !== id);
        connection.error = failure.message;
        if (connection === active) rememberLocation(true);
        // The rejected selection also cancelled its concurrent sidebar read.
        // Refill discovery under the same cancellation rules as navigation.
        const recovery = connection.snapshot.signal;
        await refresh(connection);
        if (!recovery.aborted && !connection.error) connection.error = failure.message;
      } else fail(connection, failure);
    }
  }

  async function selectWorkflow(connection: Connection, id: string, options: {
    cursor?: string; history?: 'skip' | 'replace'; draftId?: string; match?: WorkflowSearchMatchDto;
  } = {}) {
    if (!connection.session.can_inspect_workflows) return;
    if (connection === active && connection.selectedId !== id && !mayLeaveWork()) return;
    const { cursor, history, draftId, match } = options;
    const previous = connection.selectedId;
    closeConnectionForm();
    if (connection.selectedId !== id || connection.taskCursor !== cursor) cancelSnapshot(connection);
    if (connection.selectedId !== id) connection.selected = null;
    connection.selectedId = id;
    connection.taskCursor = cursor;
    // Earlier history entries may refer to a new draft that has since been accepted.
    // A draft identity alone cannot restore the old destination.
    const drawing = connection.drafts.find(({ target, id: key }) =>
      target.kind === 'existing' ? target.workflowId === id : !id && key === draftId);
    connection.visibleDraftId = drawing?.id ?? '';
    // Permission to inspect output may have changed since the previous visit.
    if (match && drawing) drawing.details = drawing.details.filter(task => task.id !== match.task_id);
    connection.searchTarget = match ? { workflowId: id, taskId: match.task_id, kind: match.result ? 'result' : 'task' } : undefined;
    if (history !== 'skip') {
      connection.view = 'work';
      rememberLocation(history === 'replace');
    }
    closeNavigation();
    if (!id && connection.visibleDraftId) return;
    const reading = refresh(connection);
    if (previous && !id) {
      // Use the retained page immediately. If a grant check cleared the
      // cards, wait for the fresh search unless the user has moved on.
      const { signal } = connection.snapshot;
      const focus = document.activeElement;
      await tick();
      if (!connection.workflows.length) { await reading; await tick(); }
      if (!signal.aborted && active === connection && !connection.selectedId && connection.view === 'work'
        && (document.activeElement === focus || document.activeElement === document.body)) {
        const cards = document.querySelectorAll<HTMLButtonElement>('.workflow-card');
        Array.from(cards).find(card => card.dataset.workflow === previous)?.focus();
      }
    }
    await reading;
  }

  async function discover(connection: Connection, search: string, cursor?: string, seek = false) {
    const focus = document.activeElement;
    const paging = focus?.hasAttribute('data-workflow-page');
    if (seek || connection.searchRemaining || connection.pageCursor !== cursor || connection.appliedSearch !== search) cancelSnapshot(connection);
    connection.searchRemaining = seek ? searchBatch : 0;
    if (seek && !cursor) {
      connection.workflows = [];
      connection.nextCursor = null;
      connection.truncated = false;
      connection.discoveryKey = undefined;
    }
    if (!seek || !cursor) connection.pageCursor = cursor;
    connection.appliedSearch = search;
    const { signal } = connection.snapshot;
    if (!paging && !seek) return refresh(connection);
    // Typing more, scrolling or choosing another control takes precedence
    // over moving focus to the first match, even if focus hasn't changed.
    const interaction = new AbortController();
    for (const event of ['input', 'keydown', 'pointerdown', 'wheel', 'focusin']) {
      document.addEventListener(event, () => interaction.abort(), { capture: true, signal: interaction.signal });
    }
    try {
      await refresh(connection);
      await tick();
      if (signal.aborted || interaction.signal.aborted || active !== connection || connection.error || connection.view !== 'work'
        || connectionForm || document.activeElement !== document.body && document.activeElement !== focus) return;
      if (!paging && !connection.workflows.length) return;
      const target = connection.workflows.length ? '.workflow-card'
        : seek && connection.nextCursor ? '[data-workflow-page="seek"]'
        : connection.nextCursor ? '[data-workflow-page="next"]' : '[data-workflow-page="first"]';
      document.querySelector<HTMLButtonElement>(target)?.focus();
    } finally { interaction.abort(); }
  }

  function continueSearch(connection: Connection) {
    if (!connection.searchRemaining) return discover(connection, connection.appliedSearch, connection.nextCursor ?? undefined, true);
    const observed = connection.pending === 'observed';
    cancelSnapshot(connection);
    if (observed) void refresh(connection, 'observed');
  }

  function ensureCanvas(connection: Connection, target: TaskDraftTarget) {
    let draft = connection.drafts.find((item) => item.target.kind === target.kind && (target.kind === 'new' || (item.target.kind === 'existing' && item.target.workflowId === target.workflowId)));
    if (!draft) {
      if (connection.drafts.length >= maxDrafts + 1) {
        const clean = connection.drafts.find((item) => !hasDraft(item) && item.id !== connection.visibleDraftId);
        if (clean) { clean.disposed = true; connection.drafts = connection.drafts.filter((item) => item !== clean); }
        else { connection.error = `This connection holds ${maxDrafts} drafts. Open and discard one before starting another; your existing drafts are intact.`; return; }
      }
      draft = createCanvas(connection.session, target);
      connection.drafts = [...connection.drafts, draft];
    }
    return connection.drafts.find((item) => item.id === draft.id)!;
  }

  async function openNewWorkflow(connection: Connection, project?: ProjectDto) {
    if (!connection.session.can_create || !connection.session.can_inspect_workflows) return;
    const draft = ensureCanvas(connection, { kind: 'new' });
    if (!draft) return;
    if (draft.target.kind !== 'new') return;
    if (project || !hasDraft(draft) && draft.target.projectId) {
      if (project && (!connection.session.can_inspect_projects || hasDraft(draft) && draft.target.projectId)) return;
      try {
        selectProject(draft, connection.projects, project?.id ?? '');
      } catch (failure) {
        connection.error = failure instanceof Error ? failure.message : 'Check project access in your draft.';
        return;
      }
    }
    connection.selectedId = '';
    connection.selected = null;
    connection.searchTarget = undefined;
    cancelSnapshot(connection);
    connection.visibleDraftId = draft.id;
    connection.view = 'work';
    connection.error = '';
    closeConnectionForm();
    closeNavigation();
    rememberLocation();
    await tick();
    if (visibleDraft?.id === draft.id && connection.view === 'work' && !hasDraft(draft)) {
      await workflowView?.addTask();
    }
  }

  function discardDrawing(connection: Connection, draft: TaskDraft) {
    if (draft.busy || draft.pending || draft.pendingUpload) return;
    if (draft.target.kind === 'new') {
      draft.disposed = true;
      connection.drafts = connection.drafts.filter((item) => item.id !== draft.id);
      if (connection.visibleDraftId === draft.id) connection.visibleDraftId = '';
    } else {
      draft.tasks = []; draft.sources = []; draft.changes = []; draft.bindings = {}; draft.conflict = false; draft.error = ''; draft.selected = ''; draft.inspector = false;
    }
    rememberLocation(true);
  }

  function draftDestination(connection: Connection, target: TaskDraftTarget) {
    if (target.kind === 'new') return target.projectId
      ? connection.projects.items.find(item => item.id === target.projectId)?.name ?? 'Check project access'
      : 'No project';
    // A revision can contain a title copied from the server. Wait for a
    // current read of the workflow before displaying either label.
    if (connection.selected?.id === target.workflowId) return connection.selected.title;
    return connection.recent.find(item => item.id === target.workflowId)?.title
      ?? connection.workflows.find(item => item.id === target.workflowId)?.title;
  }

  async function resumeDraft(connection: Connection, draft: TaskDraft) {
    if (draft.disposed || !mayLeaveWork()) return;
    if (draft.guide && !draft.tasks.length) { draft.selected = 'workflow'; draft.inspector = true; }
    if (draft.methodDraft || draft.pendingMethod) { draft.selected = 'methods'; draft.inspector = true; }
    await selectWorkflow(connection, draft.target.kind === 'existing' ? draft.target.workflowId : '', { draftId: draft.id });
  }

  function composerError(connection: Connection, failure: unknown) {
    if (failure instanceof DaemonError && (failure.authorizationLost || failure.code === 'daemon_identity_mismatch')) fail(connection, failure);
  }

  function reviewed(connection: Connection, draft: TaskDraft, workflow: WorkflowReadDto) {
    if (draft.disposed || connection.lifetime.signal.aborted || connection.selectedId !== workflow.id) return;
    if (connection.selected && connection.selected.generation > workflow.generation) return;
    cancelSnapshot(connection);
    connection.taskCursor = undefined;
    connection.selected = workflow;
  }

  async function accepted(connection: Connection, draft: TaskDraft, receipt: WorkflowReceipt) {
    if (connection.lifetime.signal.aborted || draft.disposed) return;
    if (connection.selectedId === receipt.workflow_id && connection.reading) cancelSnapshot(connection);
    const stillHere = activeId === connection.profile.id && connection.visibleDraftId === draft.id && connection.view === 'work' && !connectionForm;
    // Keep the current selection even if it changed while the reply was
    // outstanding. Only the receipt can map a submitted card to its task.
    const existing = draft.target.kind === 'existing' && draft.target.workflowId === receipt.workflow_id;
    const added = draft.tasks.some(task => task.id === draft.selected && task.version === null);
    const acceptedId = existing && added && Object.hasOwn(receipt.aliases, draft.selected)
      ? receipt.aliases[draft.selected] : undefined;
    if (acceptedId) draft.selected = acceptedId;
    else if (!existing || added || draft.sources.some(source => source.id === draft.selected)) {
      draft.selected = '';
      draft.inspector = false;
    }
    for (const alias of Object.keys(receipt.aliases)) delete draft.positions[alias];
    for (const source of draft.sources) delete draft.positions[source.id];
    draft.target = { kind: 'existing', workflowId: receipt.workflow_id, title: draft.title || draft.tasks[0]?.definition.title || (draft.target.kind === 'existing' ? draft.target.title : 'Workflow'), generation: receipt.generation };
    draft.tasks = []; draft.sources = []; draft.changes = []; draft.bindings = {}; draft.conflict = false; draft.error = ''; draft.notice = '';
    if (stillHere && !existing) await selectWorkflow(connection, receipt.workflow_id, { history: 'replace' });
    else await refresh(connection);
    await tick();
    if (!stillHere || active !== connection || visibleDraft !== draft || connection.view !== 'work' || connectionForm
      || connection.selected?.id !== receipt.workflow_id || document.activeElement !== document.body) return;
    if (draft.inspector && acceptedId && draft.selected === acceptedId) document.querySelector<HTMLElement>('.canvas-inspector')?.focus();
    else if (!draft.inspector) document.querySelector<HTMLButtonElement>('[data-add-task]')?.focus();
  }

  onDestroy(() => { cancelBootstrap(); for (const connection of connections) { connection.lifetime.abort(); connection.snapshot.abort(); connection.projectRead?.abort(); connection.client.disconnect(); } });
</script>

<svelte:window onkeydown={dismissNavigation} />
<svelte:head><meta name="description" content="Submit work to your Milkdrift daemon, follow its progress, and return to retained results." /></svelte:head>
<a class="skip-link" href="#main">Skip to workspace</a>
<div class="workspace" class:canvas-active={canvasActive}>
  <header class="app-header">
    <img class="mobile-logo" src="/milkdrift-logo.svg" alt="" width="34" height="32" />
    <button class="navigation-toggle" bind:this={navigationButton} aria-label="Workspace navigation" aria-expanded={navigationOpen} aria-controls="daemon-navigation" onclick={() => navigationOpen = !navigationOpen}>
      <svg aria-hidden="true" width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
        <path d="M4 6h16M4 12h16M4 18h16" />
      </svg>
    </button>
    <div class="workspace-context"><span class="eyebrow">{active ? active.session.daemon_name : 'Milkdrift workspace'}</span><span class="context-title">{connectionForm ? 'Connection' : active?.view === 'settings' ? 'Daemon settings' : active?.view === 'projects' ? 'Projects' : active?.view === 'methods' ? 'Methods' : active?.view === 'models' ? 'Models & agents' : visibleDraft?.target.kind === 'new' ? 'Unsaved workflow' : active?.selected?.title ?? (active?.selectedId ? 'Loading workflow…' : 'All workflows')}</span></div>
    <div class="header-status"><span class="status-dot" class:connected={!!active} aria-hidden="true"></span>{active ? 'Connected' : 'Not connected'}</div>
  </header>
  <aside id="daemon-navigation" class="sidebar" class:navigation-open={navigationOpen} aria-label="Workspace navigation">
    <div class="brand-lockup"><img class="brand-logo" src="/milkdrift-logo.svg" alt="" width="46" height="44" /><span class="brand">Milkdrift</span></div>
    <div class="sidebar-heading"><p class="eyebrow">Daemon</p><button class="quiet" onclick={addConnection} aria-label="Add daemon connection">+</button></div>
    {#if profiles.length}<label class="daemon-switcher"><span class="visually-hidden">Daemon</span><select value={activeId} onchange={(event) => { const profile = profiles.find((item) => item.id === event.currentTarget.value); if (profile) choose(profile); }}><option value="" disabled>Choose a daemon</option>{#each profiles as profile (profile.id)}<option value={profile.id}>{profile.cachedName}{connections.some((item) => item.profile.id === profile.id) ? '' : ' · Reconnect'}</option>{/each}</select></label>{/if}
    <details class="saved-connections" bind:open={savedConnectionsOpen}><summary>Saved connections</summary><ul class="connection-list">{#each profiles as profile (profile.id)}{@const connected = connections.some((item) => item.profile.id === profile.id)}<li><button class:active={activeId === profile.id} onclick={() => choose(profile)} aria-pressed={activeId === profile.id}><span class="status-dot" class:connected aria-hidden="true"></span><span>{profile.cachedName}<small>{profile.endpoint}</small><small>{connected ? 'Connected' : 'Cached name · Authenticate to reconnect'}</small></span></button><button class="quiet forget-connection" onclick={() => forget(profile)} aria-label={`Forget ${profile.cachedName} connection`}>Forget</button></li>{/each}</ul></details>
    {#if !profiles.length}<p class="sidebar-footer">Add your first daemon to start a task.</p>{/if}
    {#if active}
      {#if active.session.can_inspect_workflows}
        {#if active.session.can_create}
          {#if newDraft}
            {@const current = canvasActive && visibleDraft === newDraft}
            <button class="primary new-workflow" aria-current={current ? 'page' : undefined} disabled={current}
              onclick={() => resumeDraft(active!, newDraft!)}>{current ? 'Editing draft' : 'Resume draft'}</button>
          {:else}
            <button class="primary new-workflow" aria-label="New workflow" onclick={() => openNewWorkflow(active!)}>+ New workflow</button>
          {/if}
        {/if}
        <nav class="recent-workflows" aria-label="Recent workflows">
          <p class="eyebrow">Current & recent</p>
          {#if active.selected && !active.recent.some((item) => item.id === active!.selectedId)}<button class="active" aria-current="page" aria-label={active.selected.title} onclick={() => selectWorkflow(active!, active!.selectedId)}>{active.selected.title}<small>Current workflow</small></button>{/if}
          {#each active.recent as workflow (workflow.id)}<button aria-label={workflow.title} class:active={active.selectedId === workflow.id && active.view === 'work'} aria-current={active.selectedId === workflow.id && active.view === 'work' ? 'page' : undefined} onclick={() => selectWorkflow(active!, workflow.id)}>{workflow.title}<small>{taskCountLabel(workflow)} · {workflow.state}</small></button>{/each}
          {#if active.loading && !active.recent.length}<p class="field-hint">Loading workflows…</p>{/if}
        </nav>
      {/if}
      <nav class="workspace-navigation" aria-label="Workspace">
        {#if active.session.can_inspect_workflows}
          <button class:active={active.view === 'work' && !active.selectedId && !canvasActive && !connectionForm} onclick={showWorkflows}><span aria-hidden="true">▦</span> All workflows</button>
        {/if}
        {#if active.session.can_inspect_projects}<button class:active={active.view === 'projects'} onclick={() => showProjects()}><span aria-hidden="true">▤</span> Projects{active.projectEdit.pending ? ' · Reply unconfirmed' : active.projectEdit.dirty ? ' · Draft' : ''}</button>{/if}
        {#if active.session.can_use_methods || active.session.can_edit_methods}
          <button class:active={active.view === 'methods'} onclick={() => showMethods()}><span aria-hidden="true">▥</span> Methods{active.library.pending ? ' · Reply unconfirmed' : active.library.draft ? ' · Draft' : ''}</button>
        {/if}
        {#if active.session.can_inspect_workflows}<button class:active={active.view === 'models'} onclick={showModels}><span aria-hidden="true">✦</span> Models & agents</button>{/if}
        <button class:active={active.view === 'settings'} onclick={showSettings}><span aria-hidden="true">⚙</span> Daemon settings</button>
      </nav>
      {#if active.drafts.some(hasDraft)}
        <details class="workspace-drafts">
          <summary>Drafts ({active.drafts.filter(hasDraft).length}/{maxDrafts})</summary>
          <p class="field-hint">Drafts stay in this authenticated browser session.</p>
          {#each active.drafts.filter(hasDraft) as draft, index (draft.id)}
            {@const destination = draftDestination(active, draft.target)}
            <button onclick={() => resumeDraft(active!, draft)}>
              {destination ? draft.title || draft.tasks[0]?.definition.title || (draft.guide ? 'Workflow decision' : draft.renewal ? 'Renew allowance' : draft.methodDraft || draft.pendingMethod ? 'Method use' : 'Unsaved changes') : `Draft ${index + 1}`}
              <small>{destination ?? 'Check workflow access'}{draft.busy ? ' · Sending' : draft.pending || draft.pendingMethod || draft.pendingUpload ? ' · Reply unconfirmed' : ''}</small>
            </button>
          {/each}
        </details>
      {/if}
      <div class="connection-detail"><p class="eyebrow">Connected daemon</p><strong>{active.session.daemon_name}</strong><p class="connection-address">{active.profile.endpoint}</p><p aria-live="polite"><span class="status-dot connected" aria-hidden="true"></span> {active.observation}</p><button class="quiet" onclick={() => { if (confirmDeparture(active!)) { disconnect(active!); closeNavigation(); } }}>Disconnect</button></div>
    {/if}
    <p class="sidebar-footer">Closing this client leaves your daemon running.</p>
  </aside>
  <main id="main" class:canvas-main={canvasActive}>
    {#if globalError}<p class="notice error" role="alert">{globalError}</p>{/if}
    {#if connectionForm}
      {#key reconnectProfile?.id}<ConnectionForm profile={reconnectProfile} onconnect={connect} oncancel={closeConnectionForm} />{/key}
    {:else if active}
      {#if active.error}<p class="notice error" role="alert">{active.error}</p>{/if}
      {#key active.profile.id}
        {#if active.view === 'settings'}
          <DaemonSettings client={active.client} session={active.session} bind:draft={active.rename} bind:storage={active.storage} bind:retention={active.retention} onrenamed={renamed.bind(null, active)} onrefresh={refreshSession.bind(null, active)} onerror={fail.bind(null, active)} onback={() => { active!.view = 'work'; rememberLocation(); }} />
        {:else if active.view === 'projects' || active.view === 'methods'}
          {@const connection = active}
          {#if connection.sessionRequired}
            <div class="panel" role="status">
              {#if connection.reading}Checking access…
              {:else}<button onclick={() => refresh(connection)}>Retry access check</button>{/if}
            </div>
          {:else}
            {#key connection.observations}
              {#if connection.view === 'projects' && connection.session.can_inspect_projects}
                <ProjectSettings client={connection.client} session={connection.session} catalog={connection.projects} workflow={connection.selected}
                  workflowDraft={newDraft} onworkflow={openNewWorkflow.bind(null, connection)} onview={(id) => filterProjects(connection, id, true)}
                  bind:draft={connection.projectEdit} onpage={readProjects.bind(null, connection)} onrefresh={refreshProjects.bind(null, connection)}
                  onresync={resync.bind(null, connection)} onerror={fail.bind(null, connection)} onback={() => { connection.view = 'work'; rememberLocation(); }} />
              {:else if connection.view === 'methods' && (connection.session.can_use_methods || connection.session.can_edit_methods)}
                <MethodLibrary client={connection.client} session={connection.session} bind:library={connection.library}
                  projects={connection.projects}
                  project={connection.projects.items.find(item => item.id === connection.selected?.project_id)}
                  onerror={fail.bind(null, connection)} onworkflow={selectWorkflow.bind(null, connection)}
                  onback={() => { connection.view = 'work'; rememberLocation(); }} />
              {/if}
            {/key}
          {/if}
        {:else if active.view === 'models'}
          <ModelsAgents client={active.client} session={active.session} onrefresh={refreshSession.bind(null, active)} onerror={fail.bind(null, active)} onback={() => { active!.view = 'work'; rememberLocation(); }} />
        {:else}
          {#if canvasActive && visibleDraft}
            {@const connection = active}{@const draft = visibleDraft}
            {#key draft.id}<CanvasWorkspace bind:this={workflowView} bind:canvas={connection.drafts[visibleDraftIndex]} workflow={draft.target.kind === 'existing' && connection.selected?.id === draft.target.workflowId ? connection.selected : null} client={connection.client} session={connection.session} preferredCapability={connection.preferredCapability}
              catalog={connection.projects} onprojectpage={readProjects.bind(null, connection)} onprojects={showProjects} onmethods={showMethods}
              searchTarget={connection.searchTarget} onsearchopened={() => connection.searchTarget = undefined}
              onaccepted={accepted.bind(null, connection, draft)} onreviewed={reviewed.bind(null, connection, draft)} onrefresh={() => refresh(connection)} onpage={(cursor) => selectWorkflow(connection, connection.selectedId, { cursor, history: 'skip' })} onerror={composerError.bind(null, connection)} oncapabilitychoice={(capability) => connection.preferredCapability = capability} onmodels={showModels} ondiscard={() => discardDrawing(connection, draft)} />{/key}
          {:else if active.selectedId}
            <div class="panel" role="status">{active.reading ? 'Loading workflow…' : 'This workflow could not be loaded.'}<button onclick={() => refresh(active!)}>Retry workflow</button></div>
          {:else}
          <div class="page-heading"><div><p class="eyebrow">Workspace</p><h1>Your workflows</h1><p>Work in progress and retained results on {active.session.daemon_name}.</p></div></div>
          {#if active.session.can_inspect_projects}
            <ProjectChooser label="Filter by project" empty="All visible workflows" value={active.projectFilter}
              catalog={active.projects} filter onchange={filterProjects.bind(null, active)} onpage={readProjects.bind(null, active)} />
          {/if}
          {#if active.session.can_create && newDraft}
            <div class="notice">
              <button onclick={() => resumeDraft(active!, newDraft!)}>Resume draft · {newDraft.title || newDraft.tasks[0]?.definition.title || 'New workflow'}</button>
              <p>{draftDestination(active, newDraft.target)} · {newDraft.busy ? 'Sending' : newDraft.pending || newDraft.pendingUpload ? 'Reply unconfirmed' : 'Unsent'}. Reloading or disconnecting clears this draft.</p>
            </div>
          {:else if active.session.can_create && filteredProject}
            <div class="form-actions">
              {#if filteredProject.availability === 'available'}
                <button class="primary" onclick={() => openNewWorkflow(active!, filteredProject)}>New workflow in {filteredProject.name}</button>
                <span class="field-hint">Default access · {filteredProject.settings.allow_changes ? 'Read & write' : 'Read only'}</span>
              {:else}
                <span class="field-hint">The folder for {filteredProject.name} is unavailable.</span>
              {/if}
              <button onclick={() => openNewWorkflow(active!)}>Start without a project</button>
            </div>
          {/if}
          <form class="toolbar" onsubmit={(event) => { event.preventDefault(); discover(active!, active!.search, undefined, !!active!.search); }}><label><span class="visually-hidden">Search workflows and retained results</span><input type="search" bind:value={active.search} placeholder="Search workflows and retained results" /></label><button>Search</button><button type="button" onclick={() => refresh(active!)}>Refresh</button></form>
          {#if active.appliedSearch}
            <p class="field-hint" id="search-summary" role="status">
              {#if active.workflows.length}
                <strong>{active.workflows.length} {active.workflows.length === 1 ? 'match' : 'matches'} on this page for “{active.appliedSearch}”.</strong>
                Each workflow shows its first match.
              {/if}
              Expired task details are outside the search.
            </p>
          {/if}
          {#if active.workflows.length}
            <ul class="workflow-list" aria-describedby={active.appliedSearch ? 'search-summary' : undefined}>{#each active.workflows as workflow (workflow.id)}
              {@const match = active.appliedSearch && workflow.search_match}
              <li class:workflow-match={!!match}><button class="workflow-card" data-workflow={workflow.id} onclick={() => selectWorkflow(active!, workflow.id)}><span><h3>{workflow.title}</h3><p>{workflow.description}</p>
              {#if active.session.can_inspect_projects}
                <small>{workflow.project_id ? active.projects.items.find(item => item.id === workflow.project_id)?.name ?? 'Project outside this page' : 'No visible project'} · </small>
              {/if}
              <small>{taskCountLabel(workflow)} · Updated {timeLabel(workflow.updated_at)}</small></span><span><span class="badge {workflow.state}">{workflow.state}</span></span></button>
              {#if match}
                <button class="matched-task" onclick={() => selectWorkflow(active!, workflow.id, { match })}>
                  {match.result ? 'Read result' : 'View task'} · {match.title}
                </button>
              {/if}
            </li>{/each}</ul>
          {:else if active.searchRemaining}
            <p role="status">Checking up to {searchBatch} pages for a match…</p>
          {:else if active.loading}<p role="status">Loading workflows…</p>
          {:else if !active.error && active.appliedSearch && !active.discoveryKey}
            <p role="status">Search stopped before the first page arrived. Choose Search to try again.</p>
          {:else if !active.error && (active.nextCursor || active.pageCursor || active.truncated)}
            <div class="panel empty" role="status">
              <h2>{active.appliedSearch ? active.nextCursor ? 'No match yet' : 'No matches on this page' : 'No workflows on this page'}</h2>
              {#if active.nextCursor && active.appliedSearch}<p>Find next match checks up to {searchBatch} more pages. Next page checks just one.</p>
              {:else if active.nextCursor}<p>There’s more to check. Choose Next page to continue.</p>
              {:else if !active.truncated}<p>You’ve reached the last page. Go back to the first page or try another search.</p>{/if}
            </div>
          {:else if !active.error}
            <div class="panel empty">
              <div class="empty-symbol" aria-hidden="true">↗</div>
              {#if active.projectFilter}
                <h2>No matching workflows</h2><p>Choose another project or clear the filter to see other workflows.</p>
              {:else if active.appliedSearch}
                <h2>No matching workflows</h2><p>The daemon returned no accessible workflows for this search. Try a different title or result phrase.</p>
              {:else if newDraft}
                <h2>No submitted workflows yet</h2><p>Resume your draft to review and start the work.</p>
              {:else if active.session.can_create}
                <h2>Your first workflow starts with a task</h2><p>Choose New workflow, describe the work, and follow its progress here. Add more tasks whenever you need them.</p>
              {:else}
                <h2>No workflows available</h2><p>Workflows you have permission to inspect will appear here.</p>
              {/if}
              {#if active.session.can_create && !newDraft && !filteredProject}<button class="primary" onclick={() => openNewWorkflow(active!)}>Create a workflow</button>{/if}
            </div>
          {/if}
          {#if active.truncated && !active.nextCursor}<p class="notice warning">The search stopped early. Try a more specific title or result phrase.</p>{/if}
          {#if active.searchRemaining || active.pageCursor || active.nextCursor}
            <div class="form-actions">
              {#if active.appliedSearch && !active.workflows.length && (active.searchRemaining || active.nextCursor)}
                <button data-workflow-page="seek" onclick={() => continueSearch(active!)}>{active.searchRemaining ? 'Cancel search' : 'Find next match'}</button>
              {/if}
              {#if active.pageCursor}<button data-workflow-page="first" disabled={active.loading} onclick={() => discover(active!, active!.appliedSearch)}>First page</button>{/if}
              {#if active.nextCursor}<button data-workflow-page="next" disabled={active.loading} onclick={() => discover(active!, active!.appliedSearch, active!.nextCursor!)}>Next page</button>{/if}
            </div>
          {/if}
          {/if}
        {/if}
      {/key}
    {:else}
      <div class="page-heading"><div><p class="eyebrow">Your workspace</p><h1>Work continues here.</h1></div></div>
      <div class="panel empty">
        <div class="empty-symbol" aria-hidden="true">↗</div>
        <h2>Connect to your work</h2>
        <p>Sign in with your daemon credential to see your tasks and retained results.</p>
        {#if profiles.length}
          <select class="reconnect-choice" aria-label="Return to a saved daemon" value="" onchange={(event) => {
            const profile = profiles.find(item => item.id === event.currentTarget.value);
            if (profile) choose(profile);
          }}>
            <option value="" disabled>Choose a saved daemon</option>
            {#each profiles as profile (profile.id)}
              <option value={profile.id}>{profile.cachedName} · {profile.endpoint}</option>
            {/each}
          </select>
        {/if}
        <button class="primary" onclick={addConnection}>Connect a daemon</button>
      </div>
    {/if}
  </main>
</div>
