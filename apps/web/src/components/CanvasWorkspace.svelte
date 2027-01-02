<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { SvelteURLSearchParams } from 'svelte/reactivity';
  import { PROTOCOL, type WorkflowReceiptQuery } from '../lib/protocol.generated';
  import type { InputBinding, TaskCapability, TaskChangeDto, TaskReadDto, TaskSessionDto, TaskUploadReceipt, WorkflowLimitsDto, WorkflowReadDto, WorkflowReceipt } from '../lib/protocol.generated';
  import { addCanvasTask, addSource, assertCapacity, assertEditable, authoring, cacheTask, capabilityKey, changeCount, chooseCapability, connectBinding, copy, detailScope, freezeCanvas, hasChanges, inputSlots, matchesSummary, projectGraph, removeConnection, reviseTask, sourceBinding, stageChange, synchronizeDependencies, updateDefinition, updateInstructions, updateSource, type CanvasState, type CanvasTask, type GraphEdge } from '../lib/canvas';
  import { DaemonClient, DaemonError } from '../lib/transport';
  import { canvasBounds, delegatedCheckIssue, outputPlan as planOutputs, releaseDraftPosition } from '../lib/canvas';
  import { captureTextRequest, hasWorkerCommand } from '../lib/task-input';
  import { contextSource, executionLanes, executionTime, hasOutput, modelLimitNotice, readableReason, resultPreview, saveBlob, stateLabel, taskCountLabel, timeLabel } from '../lib/presentation';
  import WorkflowCanvas from './WorkflowCanvas.svelte';
  import WorkflowReview from './WorkflowReview.svelte';
  import MethodUses from './MethodUses.svelte';
  import MethodOrigin from './MethodOrigin.svelte';
  import OutputDownloads from './OutputDownloads.svelte';
  import CommandResults from './CommandResults.svelte';
  import { hasCommandTool, projectCheckIssue, projectCheckOutput, projectChecksRequested } from '../lib/command-results';
  import PeerRecovery from './PeerRecovery.svelte';
  import { canStartReview, canGuide, decisionLabels } from '../lib/review';
  import WorkflowSpending, { confirmsRenewal } from './WorkflowSpending.svelte';
  import WorkflowTaskLimits from './WorkflowTaskLimits.svelte';
  import ModelFollowUps from './ModelFollowUps.svelte';
  import TaskPermissions from './TaskPermissions.svelte';
  import ProjectChooser from './ProjectChooser.svelte';
  import TaskProject from './TaskProject.svelte';
  import WorkerCommand from './WorkerCommand.svelte';
  import ExecutionDetails from './ExecutionDetails.svelte';
  import ProjectReview from './ProjectReview.svelte';
  import { accessLabel, delegatedWorker, emptyCatalog, projectAccess, selectProject, writableWorker, type ProjectCatalog } from '../lib/projects';
  import '../canvas.css';

  let { canvas = $bindable(), workflow, session, client, preferredCapability, onaccepted, onreviewed, onrefresh, onpage, onerror, oncapabilitychoice, onmodels, ondiscard,
    searchTarget, onsearchopened, catalog = emptyCatalog(), onprojectpage = () => {}, onprojects = () => {}, onmethods = () => {} }: {
    canvas: CanvasState; workflow: WorkflowReadDto | null; session: TaskSessionDto; client: DaemonClient;
    preferredCapability?: TaskCapability; onaccepted: (receipt: WorkflowReceipt) => Promise<void>;
    onreviewed: (workflow: WorkflowReadDto) => void; onrefresh: () => Promise<void>;
    onpage: (cursor?: string) => Promise<void>; onerror: (failure: unknown) => void;
    oncapabilitychoice: (capability: TaskCapability) => void; onmodels: () => void; ondiscard: () => void;
    searchTarget?: { workflowId: string; taskId: string; kind: 'task' | 'result' }; onsearchopened?: () => void;
    catalog?: ProjectCatalog; onprojectpage?: (cursor?: string) => void; onprojects?: () => void; onmethods?: () => void;
  } = $props();
  const canAuthor = $derived(canvas.target.kind === 'new' ? session.can_create : !!workflow?.can_edit);
  const checkedPlan = $derived(!!workflow?.require_project_check);
  const needsNewGoal = $derived(!!workflow?.checked_goal_needs_restart);
  const canAddTasks = $derived(canAuthor && !checkedPlan);
  const projectId = $derived(canvas.target.kind === 'new' ? canvas.target.projectId : workflow?.project_id);
  const project = $derived(session.can_inspect_projects ? catalog.items.find(item => item.id === projectId) : undefined);
  const needsPreview = $derived(canvas.tasks.some(task => task.definition.execution?.kind === 'project' || task.definition.execution?.kind === 'explicit'));
  // A project preview checks access but cannot approve an older workflow
  // generation. Keep the existing explicit refresh and task version checks.
  const staleProjectDrawing = $derived(canAuthor && needsPreview && !canvas.pending && !canvas.pendingUpload
    && canvas.target.kind === 'existing' && workflow?.id === canvas.target.workflowId
    && workflow.generation > canvas.target.generation);
  let review = $state<{ drawing: NonNullable<CanvasState['pending']>; projectId: string; selected: string } | null>(null);
  function fixedByReview(id: string) {
    return workflow?.review?.protected.includes(id) || workflow?.review?.carried.includes(id);
  }
  let graph = $derived(projectGraph(canvas, workflow));
  let draftTask = $derived(canvas.tasks.find((task) => task.id === canvas.selected));
  let selectedSource = $derived(canvas.sources.find((source) => source.id === canvas.selected));
  let selectedNode = $derived(graph.nodes.find((node) => node.id === canvas.selected));
  const summary = $derived(workflow?.tasks.find(task => task.id === canvas.selected));
  let retryPoint = $state(false);
  const outside = $derived(workflow && workflow.tasks.length < workflow.task_count && !summary
    && canvas.selected && !draftTask && !selectedSource && selectedNode?.kind !== 'source'
    && !['workflow', 'methods'].includes(canvas.selected)
    && !canvas.selected.startsWith('supplied:') && !canvas.selected.startsWith('inline:'));
  // A receipt can name a task outside the page. A scope or retention change
  // invalidates its read immediately. Other progress asks for one more read.
  const pointKey = $derived(outside && canvas.inspector && workflow && canvas.target.kind === 'existing'
    && workflow.generation >= canvas.target.generation
    ? JSON.stringify([retryPoint, canvas.selected, session.daemon_id, session.actor_id, detailScope(workflow), workflow.expired_tasks]) : undefined);
  const progress = $derived(workflow && JSON.stringify([workflow.generation, workflow.updated_at]));
  interface PointRead { key: string; controller: AbortController; checking: boolean; error?: string }
  let point = $state<PointRead>();
  const selectedTask = $derived(canvas.details.find(task => task.id === canvas.selected
    && (summary ? matchesSummary(task, summary) : pointKey && point?.key === pointKey && !point.error)));
  let selectedEdges = $derived(graph.edges.filter((edge) => edge.target === canvas.selected));
  let sourceEdges = $derived(graph.edges.filter((edge) => edge.source === canvas.selected));
  let contract = $derived(draftTask ? authoring(session, draftTask.definition.capability) : selectedTask ? authoring(session, selectedTask.definition.capability) : undefined);
  const checkChoice = $derived(projectCheckOutput(contract));
  const checkHelp = $props.id();
  function checkIssue(task: CanvasTask) {
    const model = authoring(session, task.definition.capability);
    if (!model || model.generation !== task.contractGeneration)
      return 'The model changed. Reselect it and review project checks before submitting.';
    if (task.definition.actions) {
      const issue = delegatedCheckIssue(canvas);
      if (issue) return issue;
      if (!delegatedWorker(task.definition.execution, project, catalog))
        return 'Delegated checks need a writable Podman worker as the project default. For the planner, choose “Project defaults” or “No project folder or tools”.';
    } else if (!writableWorker(task.definition.execution, project, catalog))
      return 'Project checks need read and write access to an available Podman worker. Review Task access or turn off “Run project checks”.';
    return projectCheckIssue(task.definition, model, session.task_output_limit_bytes);
  }
  let connection = $state<{ source: string; target: string; output: string; slot: string; outcome: boolean; optional: boolean; order: boolean } | null>(null);
  let edge = $state<GraphEdge | null>(null);
  const reviewing = $derived(!!review && canvas.inspector && canvas.selected === review.selected && !connection && !edge);
  let reviewPanel = $state<WorkflowReview>();
  let origin = $state<HTMLButtonElement>();
  let backTo = $state('');
  let inputsOpen = $state(false);
  let sheetOpen = $state(false);
  let supplyText = $state('');
  let waitQuestion = $state('');
  let pauseOpen = $state(false);
  let limits = $state<WorkflowLimitsDto | null>(null);
  let returnTask = $state('');
  let correction = $state('');
  let redirectChoices = $state<string[]>([]);
  let correctionOpen = $state(false);
  let resultOpen = $state(false);
  const onlyTask = $derived(workflow?.task_count === 1 && workflow.tasks.length === 1 && !workflow.next_task_cursor ? workflow.tasks[0] : undefined);
  const canReadOnlyResult = $derived(!!onlyTask?.has_result && canvas.details.some(task =>
    task.id === onlyTask?.id && matchesSummary(task, onlyTask) && hasOutput(task)));
  const canReadSelected = $derived(hasOutput(selectedTask));
  const result = $derived(selectedTask?.result && !selectedTask.result_restricted ? resultPreview(selectedTask.result) : null);
  const reading = $derived(resultOpen && canReadSelected && !draftTask && !connection && !edge);
  const composing = $derived(canvas.target.kind === 'new' && canvas.tasks.length === 1 && !!draftTask && !connection && !edge);
  const checksAvailable = $derived(checkChoice && draftTask && (draftTask.definition.actions
    ? composing && delegatedWorker(draftTask.definition.execution, project, catalog)
    : writableWorker(draftTask.definition.execution, project, catalog)));
  const followUpOutput = $derived(selectedTask?.result?.follow_up_output);
  const models = $derived(session.capabilities.filter((capability) => {
    const choice = authoring(session, capability);
    return choice?.category === 'model' && choice.allows_additional_inputs && !choice.inputs.length;
  }));
  const previousModel = $derived(models.find((model) => selectedTask?.frozen
    && capabilityKey(model) === capabilityKey(selectedTask.definition.capability)
    && selectedTask.frozen.capability_generation === authoring(session, model)?.generation));
  const canAddInput = $derived(!!draftTask && !!contract && (contract.allows_additional_inputs
    || contract.inputs.some((slot) => !(slot.name in draftTask!.definition.inputs))));
  const hasDestination = $derived(graph.nodes.some((node) => node.kind === 'task' && node.id !== canvas.selected &&
    (node.draft || workflow?.tasks.some((task) => task.id === node.id && task.state === 'queued' && task.started_at === null))));
  let loading = $state(false);
  let instructionsElement: HTMLTextAreaElement | undefined = $state();
  let attachment = $state<HTMLInputElement>();
  let attachmentTarget = '';
  let inspector: HTMLElement | undefined = $state();
  let view: HTMLDivElement;
  let mounted = true;
  let detailReads = new AbortController();
  let pageReads: string[] = [];
  let pendingPage = false;
  let peerGeneration: number | undefined;
  const downloadKey = $derived(reading && selectedTask?.result && workflow
    ? JSON.stringify([session.daemon_id, session.actor_id, detailScope(workflow), selectedTask.id, selectedTask.version,
      selectedTask.result.digest, selectedTask.result.outputs]) : undefined);
  let download = $state<AbortController>();
  const downloading = $derived(!!download);
  const pendingControl = $derived(canvas.pending?.control && 'changes' in canvas.pending.request ? canvas.pending.request.changes[0] : null);
  function canSend(change: TaskChangeDto | null) {
    if (change?.kind === 'guide') return canGuide(workflow, change.decision);
    if (change?.kind === 'reconcile') return canvas.details.find(task => task.id === change.task)?.peer_recovery?.can_reconcile;
    if (change?.kind === 'renew') return workflow?.can_renew;
    if (change?.kind === 'stop') return workflow?.can_stop;
    return canAuthor;
  }
  function clearFeedback() {
    if (!canvas.pending && !canvas.pendingUpload && !canvas.busy && !canvas.conflict) {
      canvas.error = '';
      canvas.notice = '';
    }
  }
  onDestroy(() => { mounted = false; detailReads.abort(); clearFeedback(); });

  $effect(() => {
    const target = searchTarget;
    if (!target || workflow?.id !== target.workflowId) return;
    untrack(() => {
      void openTask(target.taskId, target.kind === 'result');
      onsearchopened?.();
    });
  });

  $effect(() => {
    const snapshot = workflow;
    untrack(() => {
      if (snapshot) void loadPage(snapshot);
      else cancelDetails();
    });
  });
  $effect(() => {
    const key = pointKey;
    if (!key) return;
    const controller = new AbortController();
    untrack(() => {
      // The point read supersedes this page's request even if a later
      // failure leaves no cached detail when the user returns.
      pageReads = pageReads.filter(id => id !== canvas.selected);
      canvas.details = canvas.details.filter(task => task.id !== canvas.selected);
      point = { key, controller, checking: false };
    });
    return () => { controller.abort(); point = undefined; };
  });
  $effect(() => {
    const read = point;
    if (read && progress) untrack(() => void loadSelection(read));
  });
  $effect(() => {
    if (downloadKey) return cancelDownload;
  });
  $effect(() => {
    const initial = graph.nodes.filter((node) => !canvas.positions[node.id]).map((node) => ({ id: node.id, position: node.position }));
    untrack(() => { for (const node of initial) if (Object.keys(canvas.positions).length < 600) canvas.positions[node.id] = node.position; });
  });

  function cancelDownload() {
    download?.abort();
    download = undefined;
  }

  function cancelDetails() {
    detailReads.abort();
    detailReads = new AbortController();
    pendingPage = false;
    loading = false;
  }

  async function refreshReview(accessDenied = false) {
    if (accessDenied) {
      cancelDetails();
      cancelDownload();
      canvas.details = [];
      if (point) {
        point.controller.abort();
        point.error = 'Task access changed. Check your permissions before retrying.';
      }
    }
    await onrefresh();
  }

  function readTask(workflowId: string, id: string, signal: AbortSignal) {
    return client.request<TaskReadDto>(`/v1/workflows/${encodeURIComponent(workflowId)}/tasks/${encodeURIComponent(id)}`, undefined, signal);
  }

  async function loadSelection(read: PointRead) {
    const { signal } = read.controller;
    if (read.checking || signal.aborted || canvas.disposed || !workflow || read.key !== pointKey) return;
    const id = canvas.selected;
    read.checking = true;
    try {
      let observed;
      do {
        observed = progress;
        const task = await readTask(workflow.id, id, signal);
        if (signal.aborted || canvas.disposed || read.key !== pointKey) return;
        if (task.id !== id) throw new Error('The reply did not identify this task.');
        cacheTask(canvas, task);
        read.error = undefined;
      } while (observed !== progress);
    } catch (failure) {
      if (signal.aborted || canvas.disposed || read.key !== pointKey) return;
      canvas.details = canvas.details.filter(task => task.id !== id);
      read.error = failure instanceof DaemonError && failure.status === 404
        ? 'The task is unavailable. Its details may have expired.'
        : failure instanceof Error ? failure.message : 'Could not load this task.';
      if (failure instanceof DaemonError && failure.status === 403) await refreshReview(true);
      else onerror(failure);
    } finally { read.checking = false; }
  }

  async function loadPage(snapshot: WorkflowReadDto) {
    const scope = detailScope(snapshot);
    if (canvas.detailScope !== undefined && canvas.detailScope !== scope) {
      cancelDetails();
      canvas.details = [];
      connection = null;
      edge = null;
    }
    canvas.detailScope = scope;
    // A changed total cannot identify which off-page results are still retained.
    const expired = canvas.observedExpiryCount !== snapshot.expired_tasks;
    canvas.observedExpiryCount = snapshot.expired_tasks;
    // Checks can stop or find a dispute without changing the task summary.
    // Recheck the peer without closing an unchanged result in the reader.
    const peerChanged = peerGeneration !== snapshot.generation;
    const valid = canvas.details.filter(detail => {
      const current = snapshot.tasks.find(task => task.id === detail.id);
      const selectedResult = detail.id === canvas.selected && detail.result && (pointKey || current);
      if (peerChanged && detail.peer_recovery && !selectedResult) return false;
      return current ? matchesSummary(detail, current) : !expired;
    });
    if (valid.length !== canvas.details.length) canvas.details = valid;
    const queue = snapshot.tasks.filter(task => {
      const cached = valid.find(detail => detail.id === task.id);
      return !cached || peerChanged && cached.peer_recovery;
    });
    if (!queue.length) return;
    if (loading) { pendingPage = true; return; }
    pageReads = queue.map(task => task.id);
    peerGeneration = snapshot.generation;
    const { signal } = detailReads;
    loading = true;
    try {
      await Promise.all(Array.from({ length: Math.min(4, queue.length) }, async () => {
        while (queue.length && !signal.aborted && !canvas.disposed) {
          const index = queue.findIndex(task => task.id === canvas.selected);
          const [task] = queue.splice(Math.max(0, index), 1);
          const currentSummary = () => pageReads.includes(task.id)
            ? workflow?.tasks.find(item => item.id === task.id) : undefined;
          if (!currentSummary()) continue;
          let detail: TaskReadDto;
          try { detail = await readTask(snapshot.id, task.id, signal); }
          catch (failure) {
            if (signal.aborted || canvas.disposed) return;
            if (failure instanceof DaemonError && (failure.authorizationLost || failure.code === 'daemon_identity_mismatch')) throw failure;
            if (!currentSummary()) continue;
            canvas.details = canvas.details.filter(detail => detail.id !== task.id);
            throw failure;
          }
          if (signal.aborted || canvas.disposed) return;
          const current = currentSummary();
          if (!current || !matchesSummary(detail, current)) continue;
          if (detail.peer_recovery && workflow?.generation !== snapshot.generation) pendingPage = true;
          else cacheTask(canvas, detail);
        }
      }));
    } catch (failure) {
      if (!signal.aborted && !canvas.disposed) { peerGeneration = undefined; cancelDetails(); report(failure); }
    } finally {
      if (!signal.aborted) {
        loading = false;
        if (pendingPage && workflow && !canvas.disposed) {
          pendingPage = false;
          void loadPage(workflow);
        }
      }
    }
  }

  function report(failure: unknown) { canvas.error = failure instanceof Error ? failure.message : String(failure); onerror(failure); }
  function attempt(action: () => void) { try { canvas.error = ''; canvas.notice = ''; action(); } catch (failure) { report(failure); } }
  function editable(id: string): CanvasTask {
    assertEditable(canvas);
    if (fixedByReview(id)) throw new Error('Review the direction first. This task is protected or was carried forward.');
    const draft = canvas.tasks.find((item) => item.id === id);
    if (draft) return draft;
    const task = canvas.details.find((item) => item.id === id);
    if (!task) throw new Error('Load this task’s details before changing it. Tasks outside this page remain intact.');
    if (canvas.target.kind === 'existing' && !hasChanges(canvas) && workflow) canvas.target.generation = workflow.generation;
    return reviseTask(canvas, task, session);
  }

  function addDraft(capability?: TaskCapability, followUp = false) {
    if (projectId && !project) throw new Error('Refresh the project choices before adding a task. This registration is unavailable.');
    return addCanvasTask(canvas, session, capability, project ? projectAccess(project.generation, followUp ? 'none' : 'project') : undefined);
  }

  export async function addTask() {
    if (!canAddTasks) return;
    attempt(() => { if (canvas.target.kind === 'existing' && !hasChanges(canvas) && workflow) canvas.target.generation = workflow.generation; addDraft(preferredCapability); connection = null; edge = null; });
    await tick(); instructionsElement?.focus();
  }
  export function canNavigate() { return true; }

  async function followUp(model: TaskCapability) {
    const source = selectedTask, output = followUpOutput;
    if (!source || !output || !workflow || canvas.target.kind !== 'existing') return;
    if (!hasChanges(canvas)) canvas.target.generation = workflow.generation;
    attempt(() => {
      const task = addDraft(model, true);
      try {
        connectBinding(canvas, task, { kind: 'task_output', task: source.id, output, optional: false }, session, 'context');
      } catch (failure) {
        canvas.tasks = canvas.tasks.filter((item) => item.id !== task.id);
        delete canvas.positions[task.id];
        canvas.selected = source.id;
        throw failure;
      }
      resultOpen = false;
    });
    await tick();
    instructionsElement?.focus();
  }

  async function openTask(id: string, ready = false, from = '') {
    select(id);
    backTo = from;
    resultOpen = ready;
    if (ready) sheetOpen = true;
    await tick();
    inspector?.focus({ preventScroll: true });
  }
  function activate(id: string, button: HTMLButtonElement) {
    origin = button;
    void openTask(id);
  }

  const canSetupReview = $derived(workflow && !checkedPlan && !canvas.guide && canStartReview(workflow, session));
  async function openReview() {
    await openTask('workflow', true);
    reviewPanel?.showCurrent();
  }
  async function setupReview() {
    const source = canvas.selected;
    await openTask('workflow', true, source);
    await reviewPanel?.setupReview();
  }

  async function backToDraft() {
    review = null;
    await tick();
    (instructionsElement ?? inspector)?.focus();
  }

  function select(id: string) {
    clearFeedback();
    backTo = '';
    if (inspector) inspector.scrollTop = 0;
    if (id === 'workflow' && canvas.selected !== 'workflow') returnTask = draftTask?.id ?? '';
    review = null;
    canvas.selected = id; canvas.inspector = true; connection = null; edge = null; correctionOpen = false; resultOpen = false; supplyText = '';
    if (workflow?.tasks.some((task) => task.id === id) && !canvas.details.some((task) => task.id === id) && !loading) {
      void loadPage(workflow);
    }
  }
  async function closeInspector() {
    review = null;
    clearFeedback();
    sheetOpen = false; canvas.inspector = false; resultOpen = false; connection = null; edge = null;
    await tick();
    if (!mounted || canvas.inspector) return;
    const node = Array.from(view.querySelectorAll<HTMLElement>('[data-node]')).find((item) => item.dataset.node === canvas.selected);
    // Prefer the named way back over a generic off-page prerequisite.
    const button = view.querySelector<HTMLButtonElement>('[data-return-task]')
      ?? node?.querySelector<HTMLButtonElement>('.node-content')
      ?? view.querySelector<HTMLButtonElement>('.list-node[aria-pressed=true]')
      ?? view.querySelector<HTMLButtonElement>('button[aria-pressed=true]');
    if (origin?.isConnected && origin.closest('.execution-row')) origin.focus();
    else button?.focus();
    origin = undefined;
  }

  function sourcePorts(id: string) {
    const draft = canvas.tasks.find((task) => task.id === id);
    const actual = canvas.details.find((task) => task.id === id);
    const metadata = authoring(session, draft?.definition.capability ?? actual?.definition.capability ?? { id: '', operation: '' });
    if (draft?.version === null) return metadata?.outputs.flatMap(port => {
      if (port.name === 'project_check') return draft.definition.outputs.project_check && !checkIssue(draft) ? [{ ...port, label: 'Project check receipt', required: true }] : [];
      return port.name !== 'command_results' || hasCommandTool(draft.definition, project) ? [port] : [];
    }) ?? [];
    const declarations = draft?.definition.outputs ?? actual?.definition.outputs ?? {};
    const published = actual?.result?.outputs ?? {};
    return [...new Set([...Object.keys(declarations), ...Object.keys(published)])].map(name => {
      const label = name === 'project_check' ? 'Project check receipt'
        : metadata?.outputs.find(port => port.name === name)?.label ?? name.replaceAll('_', ' ');
      return {
        name, label: actual?.result && !published[name] ? `${label} · Not published` : label,
        required: declarations[name]?.required ?? true,
        media_type: declarations[name]?.media_type ?? published[name]?.media_type ?? null,
        max_bytes: declarations[name]?.max_bytes ?? session.task_output_limit_bytes,
        available: actual?.result_restricted ? false : published[name]?.available ?? (declarations[name]?.required === false || !actual?.result),
      };
    });
  }

  const connectionPorts = $derived(connection ? sourcePorts(connection.source) : []);
  const targetDraft = $derived(connection ? canvas.tasks.find((task) => task.id === connection!.target) : undefined);
  const targetContract = $derived(targetDraft ? authoring(session, targetDraft.definition.capability) : undefined);
  const availableSlots = $derived(targetContract?.inputs.filter((slot) => !(slot.name in (targetDraft?.definition.inputs ?? {}))) ?? []);
  const outputPlan = $derived(connection && !connection.outcome && !connection.order ? draftOutputPlan(connection.source, connection.output) : null);

  function includeCommandOutput(task: CanvasTask, include: boolean) {
    const outputs = { ...task.definition.outputs };
    if (include) {
      const proposed = draftOutputPlan(task.id, 'command_results')?.command_results;
      const used = Object.values(outputs).reduce((total, output) => total + output.max_bytes, 0);
      if (!proposed || proposed.max_bytes + used > session.task_output_limit_bytes) {
        throw new Error('This task has no room for command output. Remove an unused result first.');
      }
      outputs.command_results = proposed;
    } else delete outputs.command_results;
    updateDefinition(canvas, task, { ...task.definition, outputs });
  }

  function setProjectChecks(task: CanvasTask, input: HTMLInputElement) {
    const outputs = { ...task.definition.outputs };
    const actions = task.definition.actions && { ...task.definition.actions };
    const enable = input.checked;
    input.checked = projectChecksRequested(task.definition);
    if (enable) {
      const issue = checkIssue(task);
      if (issue || !checkChoice) throw new Error(issue ?? 'Refresh the model choices before running project checks.');
      if (actions) actions.require_project_check = true;
      else outputs.project_check = checkChoice;
    } else {
      delete outputs.project_check;
      if (actions) delete actions.require_project_check;
    }
    updateDefinition(canvas, task, { ...task.definition, actions, outputs });
  }

  function draftOutputPlan(id: string, name: string) {
    const producer = canvas.tasks.find((task) => task.id === id && task.version === null);
    if (!producer || !name) return null;
    return planOutputs(session, producer.definition, name);
  }

  function beginConnection(source: string, target = '', order = false) {
    attempt(() => {
      if (canvas.pending || canvas.pendingUpload || canvas.busy) throw new Error('Recover this pending submission before changing connections.');
      if (target) editable(target);
      const ports = sourcePorts(source);
      const task = canvas.tasks.find((item) => item.id === source) ?? canvas.details.find((item) => item.id === source);
      const metadata = task ? authoring(session, task.definition.capability) : undefined;
      connection = { source, target, output: ports.length === 1 ? ports[0].name : metadata?.default_output ?? '', slot: '', outcome: false, optional: false, order };
      edge = null; canvas.inspector = true;
      if (target) chooseDestination(target);
    });
  }

  function chooseDestination(id: string) {
    attempt(() => {
      if (!connection) return;
      const task = editable(id); connection.target = id;
      const { slots, additional } = inputSlots(task, session);
      connection.slot = !additional && slots.length === 1 ? slots[0].name : '';
    });
  }

  function pruneUnusedResults(task: CanvasTask) {
    const metadata = authoring(session, task.definition.capability);
    if (!metadata) return;
    const outputs = { ...task.definition.outputs };
    for (const name of Object.keys(outputs)) {
      if (name === 'project_check') continue;
      const used = canvas.tasks.some((consumer) => Object.values(consumer.definition.inputs).some((input) => input.kind === 'task_output' && input.task === task.id && input.output === name));
      if (!used && !metadata.outputs.some((port) => port.name === name)) delete outputs[name];
    }
    task.definition.outputs = outputs;
  }

  function confirmConnection() {
    attempt(() => {
      if (!connection?.source || !connection.target) throw new Error('Choose the task that should receive this input.');
      if (connection.source === connection.target) throw new Error('A task cannot receive its own result.');
      const beforeTasks = copy(canvas.tasks), beforeBindings = { ...canvas.bindings };
      try {
      const task = editable(connection.target);
      if (connection.order) { task.explicitDependencies = [...new Set([...task.explicitDependencies, connection.source])]; synchronizeDependencies(task); }
      else {
        let binding: InputBinding;
        let producer: CanvasTask | undefined;
        let allocated: ReturnType<typeof draftOutputPlan> = null;
        const source = canvas.sources.find((item) => item.id === connection!.source);
        if (source) binding = sourceBinding(source);
        else if (graph.nodes.find((node) => node.id === connection!.source)?.kind === 'source') {
          const existing = graph.edges.find((item) => item.source === connection!.source)?.binding;
          if (!existing || existing.kind !== 'inline' && existing.kind !== 'supplied') throw new Error('This input is unavailable. Reload its source before connecting it.');
          if (graph.nodes.find((node) => node.id === connection!.source)?.detail === 'Access restricted' || graph.nodes.find((node) => node.id === connection!.source)?.detail === 'Input expired') throw new Error('This input is restricted or expired. Select an available source.');
          binding = copy(existing);
        }
        else if (connection.outcome) binding = { kind: 'settled_outcome', task: connection.source };
        else {
          const port = sourcePorts(connection.source).find((item) => item.name === connection!.output);
          if (!port || 'available' in port && !port.available) throw new Error('Choose an available, real result from this task.');
          binding = { kind: 'task_output', task: connection.source, output: port.name, optional: !port.required && connection.optional };
          producer = canvas.tasks.find((item) => item.id === connection!.source && item.version === null);
          if (producer) { allocated = draftOutputPlan(producer.id, port.name); if (!allocated) throw new Error('The result allowance is unavailable or an earlier connection no longer matches this agent. Refresh Models & agents and reconnect its results.'); }
        }
        connectBinding(canvas, task, binding, session, connection.slot || undefined, source?.id);
        if (producer && allocated) producer.definition.outputs = allocated;
      }
      assertCapacity(canvas);
      const target = connection.target;
      connection = null; select(target);
      canvas.notice = `Connected to ${task.definition.title || 'New task'}.`;
      } catch (failure) { canvas.tasks = beforeTasks; canvas.bindings = beforeBindings; throw failure; }
    });
  }

  function addText(target = '', missing = false) {
    attempt(() => {
      if (canvas.target.kind === 'existing' && !hasChanges(canvas) && workflow) canvas.target.generation = workflow.generation;
      const source = addSource(canvas, missing ? 'Required input' : 'Text input', missing ? null : { kind: 'text', text: '' });
      if (target) {
        const task = editable(target), slots = inputSlots(task, session);
        if (slots.additional || slots.slots.length === 1) connectBinding(canvas, task, sourceBinding(source), session, slots.additional ? undefined : slots.slots[0].name, source.id);
        else beginConnection(source.id, target);
      }
    });
  }

  async function captureFile(file?: File, target = '') {
    const current = canvas, connectionClient = client, reportError = onerror;
    if (!canAuthor || current.busy || current.disposed || current.pending || file && current.pendingUpload) return;
    if (file && current.target.kind === 'existing' && !hasChanges(current) && workflow) current.target.generation = workflow.generation;
    current.busy = true; current.error = ''; current.notice = '';
    try {
      if (file) current.pendingUpload = { request: await captureTextRequest(file, session.input_limit_bytes), target };
      if (current.disposed || !current.pendingUpload) return;
      const pending = current.pendingUpload;
      const receipt = await connectionClient.request<TaskUploadReceipt>('/v1/task-inputs', pending.request);
      if (current.disposed) return;
      current.pendingUpload = null; current.busy = false;
      const previous = current.selected;
      const inspecting = current.inspector;
      let source;
      try { source = addSource(current, receipt.name, { kind: 'uploaded', input_id: receipt.input_id }); }
      catch (failure) { current.pendingUpload = pending; throw failure; }
      if (pending.target) {
        const task = editable(pending.target), slots = inputSlots(task, session);
        if (slots.additional || slots.slots.length === 1) {
          connectBinding(current, task, sourceBinding(source), session, slots.additional ? undefined : slots.slots[0].name, source.id);
          current.selected = previous;
          current.inspector = inspecting;
          current.notice = `Attached ${receipt.name} to ${task.definition.title || 'New task'}.`;
        } else if (mounted) beginConnection(source.id, pending.target);
      }
    } catch (failure) {
      if (current.disposed) return;
      current.error = failure instanceof Error ? failure.message : 'The file capture could not be confirmed.';
      if (failure instanceof DaemonError && failure.status >= 400 && failure.status < 500) current.pendingUpload = null;
      reportError(failure);
    } finally { if (!current.disposed) current.busy = false; }
  }

  function attachFile(target = '') { attachmentTarget = target; attachment?.click(); }

  async function submit(mode: 'send' | 'receipt' | 'replay' = 'send', approval?: NonNullable<typeof review>) {
    const current = canvas, connectionClient = client, accept = onaccepted, refresh = onrefresh, reportError = onerror;
    if (current.disposed || current.busy || current.pendingUpload || current.conflict && !current.pending?.control) return;
    if (mode !== 'send' && !current.pending) return;
    const control = pendingControl;
    if (mode !== 'receipt' && !canSend(control)) return;
    if (!current.pending) {
      for (const task of current.tasks) {
        const issue = projectChecksRequested(task.definition) && checkIssue(task);
        if (issue) {
          select(task.id);
          current.error = issue;
          return;
        }
      }
    }
    if (!current.pending && workflow?.review?.direction) {
      const proposed = current.tasks.find(task => task.definition.actions);
      if (proposed) {
        select(proposed.id);
        current.error = 'This workflow has an objective. Turn off task proposals in Tools & autonomy before submitting.';
        return;
      }
    }
    if (!current.pending && projectId) {
      const missing = current.tasks.find(task => task.version === null && (!task.definition.execution || task.definition.execution.kind === 'standalone'));
      if (missing) {
        select(missing.id);
        current.error = 'This workflow now belongs to a project. Choose Task access for this draft before submitting.';
        return;
      }
    }
    if (!current.pending && !approval && draftTask && !draftTask.definition.instructions.trim()) {
      current.error = 'Describe what this task should do.';
      sheetOpen = true;
      await tick();
      instructionsElement?.focus();
      return;
    }
    if (!current.pending && !approval && needsPreview) {
      attempt(() => {
        if (!project) throw new Error('This project is unavailable. Refresh or choose another registration.');
        review = { drawing: freezeCanvas(current, session), selected: current.selected, projectId: project.id };
        canvas.inspector = true;
        sheetOpen = true;
        connection = null;
        edge = null;
        if (inspector) inspector.scrollTop = 0;
      });
      await tick();
      if (reviewing) inspector?.focus();
      return;
    }
    current.error = ''; current.busy = true;
    try {
      if (!current.pending) {
        const freshSession = await connectionClient.request<TaskSessionDto>('/v1/session');
        if (current.disposed) return;
        if (freshSession.daemon_id !== current.daemonId || freshSession.actor_id !== current.actorId) throw new DaemonError('unauthorized', 'The authenticated daemon or actor changed. Reconnect before authoring work.', 401);
        if (!freshSession.can_inspect_workflows) throw new DaemonError('unauthorized', 'Workflow access was removed.', 403);
        if (!canSend(control)) throw new Error('You no longer have permission to submit this drawing. Your draft is retained.');
        if (current.target.kind === 'new' && !freshSession.can_create) throw new Error('You no longer have permission to create a workflow. Your draft is retained.');
        const drawing = freezeCanvas(current, freshSession);
        if (approval) {
          drawing.request.request_id = approval.drawing.request.request_id;
          if (!freshSession.can_inspect_projects || approval.projectId !== project?.id
            || JSON.stringify(drawing) !== JSON.stringify(approval.drawing))
            throw new Error('The drawing or project changed. Review access again before submitting.');
          review = null;
        }
        current.pending = drawing;
      }
      const pending = current.pending;
      let path = pending.path;
      if (mode === 'receipt') {
        const original: WorkflowReceiptQuery = { ...PROTOCOL, workflow: current.target.kind === 'existing' ? current.target.workflowId : null };
        const query = new SvelteURLSearchParams({ major: String(original.major), minor: String(original.minor) });
        if (original.workflow) query.set('workflow', original.workflow);
        path = `/v1/workflow-requests/${encodeURIComponent(pending.request.request_id)}/verify?${query}`;
      }
      const receipt = await connectionClient.request<WorkflowReceipt>(path, pending.request);
      if (current.disposed) return;
      if (!control && 'changes' in pending.request
        && (receipt.request_id !== pending.request.request_id || current.target.kind !== 'existing'
          || receipt.workflow_id !== current.target.workflowId || receipt.generation <= pending.request.expected_generation)) {
        throw new Error('The reply did not confirm these changes. Find the submission receipt before trying again.');
      }
      if (control?.kind === 'guide' || control?.kind === 'reconcile') {
        if (receipt.request_id !== pending.request.request_id || current.target.kind !== 'existing'
          || receipt.workflow_id !== current.target.workflowId || !('changes' in pending.request)
          || receipt.generation !== pending.request.expected_generation + 1) {
          throw new Error('The reply did not confirm this decision. Find its receipt before making another decision.');
        }
        if (control.kind === 'guide') current.guide = undefined;
      }
      if (control?.kind === 'renew') {
        if (!receipt.renewal || !confirmsRenewal(receipt.renewal, control.renewal)
          || receipt.request_id !== pending.request.request_id || receipt.renewal.actor !== current.actorId
          || current.target.kind !== 'existing' || receipt.workflow_id !== current.target.workflowId) {
          throw new Error('The reply did not confirm this renewal. Find its receipt before approving another renewal.');
        }
        current.renewalReceipt = receipt.renewal;
        current.renewal = null;
      }
      for (const task of current.tasks) {
        const id = receipt.aliases[task.id];
        if (id) releaseDraftPosition(current, task, id);
      }
      current.pending = null;
      if (control && 'changes' in pending.request) {
        // A staged drawing may depend on the old policy or direction.
        if (current.target.kind === 'existing' && current.target.generation === pending.request.expected_generation
          && (control.kind !== 'renew' && control.kind !== 'guide' || !hasChanges(current))) current.target.generation = receipt.generation;
        current.notice = control.kind === 'guide' ? `${decisionLabels[control.decision.kind]} accepted at generation ${receipt.generation}. ${control.decision.kind === 'stop' ? 'Entered work may still settle and incur charges.' : ''}`
          : control.kind === 'reconcile' ? 'Observation recorded. Check the task for the confirmed outcome or any remaining hold.'
          : control.kind === 'renew' ? 'Renewal accepted. Pauses and holds remain in place.'
          : control.kind === 'wait' ? 'Pause accepted. Work that has already entered may continue.'
          : control.kind === 'resume' || control.kind === 'continue' ? 'Resume accepted. Eligible work can continue.'
          : 'Stop request accepted. Check the task for its outcome.';
        if (mounted) {
          await refresh();
          if (control.kind === 'guide' && canvas.selected === 'workflow' && inspector) {
            await tick();
            reviewPanel?.showCurrent();
          }
        }
      } else await accept(receipt);
    } catch (failure) {
      if (current.disposed) return;
      current.error = failure instanceof Error ? failure.message : 'The daemon reply could not be confirmed.';
      // Scope and queue checks can refuse a replay before receipt lookup.
      if ((control?.kind === 'guide' || control?.kind === 'reconcile' || !control && projectId) && failure instanceof DaemonError && failure.status === 403) {
        if (mode === 'send' && failure.code !== 'uncertain') current.pending = null;
        if (mounted) await refreshReview(true);
        else current.details = [];
        return;
      }
      if (mode !== 'receipt' && failure instanceof DaemonError && failure.code !== 'uncertain'
        && !(mode === 'replay' && failure.status === 429) && failure.status >= 400 && failure.status < 500) {
        current.pending = null;
        if (!control) {
          current.conflict = current.target.kind === 'existing' && failure.status === 409;
          if (current.conflict) {
            current.notice = '';
            if (failure.message.startsWith('invalid task transition: stale workflow generation:')) {
              current.error = 'The workflow changed before your edits could be applied. Your edits are still here.';
            }
          }
          if (projectId && failure.status === 409 && mounted) await refresh();
        }
        else if (failure.status === 409) {
          if (control.kind === 'renew' && current.renewal) current.renewal.reviewRequired = true;
          current.notice = 'The workflow changed. Review its current state before choosing this action again. Your drawing is retained.';
          if (mounted) await refresh();
        }
      }
      reportError(failure);
    } finally { if (!current.disposed) current.busy = false; }
  }

  async function control(change: Extract<TaskChangeDto, { kind: 'wait' | 'resume' | 'continue' | 'stop' | 'renew' | 'guide' | 'reconcile' }>, generation = workflow?.generation) {
    if (!workflow || generation === undefined || canvas.target.kind !== 'existing' || canvas.target.workflowId !== workflow.id
      || canvas.disposed || canvas.busy || canvas.pending || canvas.pendingUpload) return;
    if (!canSend(change) || generation !== workflow.generation) return;
    canvas.pending = {
      path: `/v1/workflows/${encodeURIComponent(workflow.id)}/changes`, control: true,
      request: { request_id: change.kind === 'stop' ? canvas.details.find((task) => task.id === change.task)!.stop_request_id : crypto.randomUUID(), expected_generation: generation, changes: [change] },
    };
    await submit();
  }

  async function refreshConflict() {
    const current = canvas;
    if (current.target.kind !== 'existing' || current.busy) return;
    review = null;
    const { signal } = detailReads;
    current.busy = true;
    try {
      const snapshot = await client.request<WorkflowReadDto>(`/v1/workflows/${encodeURIComponent(current.target.workflowId)}`, undefined, signal);
      if (signal.aborted || current.disposed || current.target.kind !== 'existing') return;
      if (!workflow?.can_edit || snapshot.id !== current.target.workflowId || snapshot.id !== workflow.id || !snapshot.can_edit) {
        await onrefresh();
        return;
      }
      for (const draft of current.tasks.filter((task) => task.version !== null)) {
        const actual = await readTask(snapshot.id, draft.id, signal);
        if (signal.aborted || current.disposed || !workflow?.can_edit || workflow.id !== snapshot.id) return;
        if (actual.id !== draft.id) throw new Error('The reply did not identify this task.');
        // Live progress can overtake either read. A start permanently rules
        // out this edit, but an older snapshot cannot authorize a resubmit.
        const live = workflow.generation >= snapshot.generation ? workflow.tasks.find(task => task.id === draft.id) : undefined;
        const title = live?.title ?? actual.definition.title;
        if (actual.started_at !== null || live?.started_at != null) throw new Error(`${title} has started. Your edit is still here. Copy it into a new task or choose Discard edit.`);
        if (actual.state !== 'queued' || (live && live.state !== 'queued')) throw new Error(`${title} can no longer be edited. Your draft is still here.`);
        if (actual.version !== draft.version || (live && live.version !== draft.version)) throw new Error(`${title} was edited elsewhere. Discard this task’s proposed edit and review its latest connections before editing again.`);
      }
      if (snapshot.generation < workflow.generation) {
        current.error = 'The workflow changed again while you were reviewing it. Your edits are still here. Refresh to check the latest tasks.';
        return;
      }
      current.target.generation = snapshot.generation; current.conflict = false; current.error = '';
      current.notice = 'Workflow refreshed. Review your retained changes before applying them.';
      onreviewed(snapshot);
    } catch (failure) { if (!signal.aborted && !current.disposed) report(failure); }
    finally { if (!current.disposed) current.busy = false; }
  }

  function stage(change: CanvasState['changes'][number]) { attempt(() => { if (canvas.target.kind === 'existing' && !hasChanges(canvas) && workflow) canvas.target.generation = workflow.generation; stageChange(canvas, change); }); }
  function discardTask(task: CanvasTask) {
    attempt(() => {
      assertEditable(canvas);
      if (task.version === null && canvas.tasks.some((item) => item.id !== task.id && item.definition.dependencies.includes(task.id))) throw new Error('Disconnect this draft’s consumers before discarding it.');
      canvas.tasks = canvas.tasks.filter((item) => item.id !== task.id);
      releaseDraftPosition(canvas, task);
      for (const key of Object.keys(canvas.bindings)) if (key.startsWith(`${task.id}:`)) delete canvas.bindings[key];
      canvas.inspector = false; canvas.selected = ''; canvas.conflict = false;
    });
  }

  function canChangeInputs(id: string) {
    if (!canAddTasks || fixedByReview(id)) return false;
    return canvas.tasks.some(task => task.id === id && task.version === null)
      || workflow?.tasks.some(task => task.id === id && task.state === 'queued' && task.started_at === null);
  }
  function inspectEdge(value: GraphEdge) {
    clearFeedback();
    edge = value; connection = null; canvas.inspector = true;
    if (inspector) inspector.scrollTop = 0;
    void tick().then(() => inspector?.focus({ preventScroll: true }));
  }
  const captured = $derived(edge?.input
    ? canvas.details.find(task => task.id === edge?.target)?.frozen?.inputs[edge.input] : undefined);
  function deleteEdge() {
    attempt(() => {
      if (!edge) return;
      const task = editable(edge.target), binding = edge.binding;
      if (edge.input) {
        removeConnection(task, edge.input);
        delete canvas.bindings[`${task.id}:${edge.input}`];
        if (task.version === null && binding?.kind === 'inline' && edge.source.startsWith('inline:')) delete canvas.positions[edge.source];
      }
      else { task.explicitDependencies = task.explicitDependencies.filter((id) => id !== edge!.source); synchronizeDependencies(task); }
      if (binding?.kind === 'task_output' && binding.output !== 'project_check') {
        const producer = canvas.tasks.find((item) => item.id === binding.task && item.version === null);
        if (producer && !canvas.tasks.some((item) => Object.values(item.definition.inputs).some((input) => input.kind === 'task_output' && input.task === producer.id && input.output === binding.output))) {
          const outputs = { ...producer.definition.outputs }; delete outputs[binding.output]; producer.definition.outputs = outputs;
        }
      }
      edge = null; canvas.notice = 'Connection removed from the drawing. Existing ordering prerequisites remain until you remove their Run after connection.';
    });
  }

  function createCorrection(task: TaskReadDto) {
    attempt(() => {
      if (task.definition.execution?.kind === 'restricted') throw new Error('Project execution details are restricted. Ask for project access before creating a correction.');
      if (canvas.target.kind === 'existing' && !hasChanges(canvas) && workflow) canvas.target.generation = workflow.generation;
      const selected = canvas.selected, inspectorOpen = canvas.inspector;
      const draft = addDraft(task.definition.capability);
      try {
      const beforeEntry = task.state === 'failed' && task.frozen?.entered === false;
      draft.definition = { ...copy(task.definition), title: `Correction: ${task.definition.title}`, instructions: beforeEntry ? task.definition.instructions : '', corrective_of: task.id };
      // The original still needs an adopted result. An unsuccessful attempt
      // should not add another obligation to a checked plan.
      if ((task.definition.outputs.project_check || checkedPlan) && ['failed', 'stopped'].includes(task.state))
        draft.definition.required = false;
      if (project) {
        const binding = draft.definition.execution?.kind === 'bound' ? draft.definition.execution.binding : null;
        draft.definition.execution = binding ? {
          kind: 'explicit', expected_generation: project.generation, access: binding.access, tools: binding.tools,
          settings: { environment: binding.settings.environment, allow_changes: binding.settings.allow_changes },
        }
          : projectAccess(project.generation, 'none');
        if (!binding) {
          if (draft.definition.paths.length || draft.definition.tools.length)
            canvas.notice = 'This correction starts without the original native permissions. Choose Task access to use the associated project.';
          draft.definition.paths = [];
        }
        draft.definition.tools = [];
      }
      draft.titleEdited = true; draft.explicitDependencies = [...task.definition.dependencies];
      assertCapacity(canvas);
      canvas.selected = draft.id;
      } catch (failure) { canvas.tasks = canvas.tasks.filter((item) => item.id !== draft.id); delete canvas.positions[draft.id]; canvas.selected = selected; canvas.inspector = inspectorOpen; throw failure; }
    });
    void tick().then(() => instructionsElement?.focus());
  }

  const redirectCandidates = $derived(selectedTask ? canvas.details.flatMap(task => {
    if (task.state !== 'queued' || task.started_at !== null) return [];
    return Object.entries(task.definition.inputs).flatMap(([name, input]) =>
      input.kind === 'task_output' && input.task === selectedTask.id ? [{
        key: JSON.stringify([task.id, task.version, name]), label: task.definition.title,
        redirect: { consumer: task.id, expected_version: task.version, input: name },
      }] : []);
  }) : []);
  const corrections = $derived(selectedTask ? canvas.details.filter(task => task.state === 'completed' && corrects(task, selectedTask.id)) : []);
  const missingConsumers = $derived(checkedPlan && workflow && canvas.details.length < workflow.task_count);
  function corrects(task: TaskReadDto, original: string): boolean {
    const seen: string[] = [];
    let target = task.definition.corrective_of;
    while (target && !seen.includes(target)) { if (target === original) return true; seen.push(target); target = canvas.details.find((item) => item.id === target)?.definition.corrective_of ?? null; }
    return false;
  }
  function adoptCorrection() {
    if (!selectedTask || !correction || missingConsumers) return;
    const redirects = redirectCandidates.filter(item => checkedPlan || redirectChoices.includes(item.key)).map(item => item.redirect);
    if (!checkedPlan && redirects.length !== redirectChoices.length || !corrections.some(task => task.id === correction)) {
      canvas.error = 'A selection changed or is no longer loaded. Review the correction and choose the future tasks again.';
      correctionOpen = false;
      return;
    }
    stage({ kind: 'adopt_correction', task: selectedTask.id, correction, redirects });
    correctionOpen = false;
  }

  const supplyWait = $derived.by(() => {
    if (!workflow) return '';
    if (workflow.task_count > canvasBounds.tasks) return `Shared input replacement needs a review of every task. This workflow exceeds the canvas limit of ${canvasBounds.tasks} tasks.`;
    if (canvas.details.length >= workflow.task_count) return '';
    if (loading) return 'Checking which tasks will use this input…';
    return 'Load the remaining task details before replacing this input. Check the other pages if needed.';
  });

  function supplyShared() {
    attempt(() => {
      if (!canvas.selected.startsWith('supplied:')) return;
      if (supplyWait) throw new Error(supplyWait);
      if (canvas.target.kind === 'existing' && !hasChanges(canvas) && workflow) canvas.target.generation = workflow.generation;
      stageChange(canvas, { kind: 'bind_input', name: canvas.selected.slice('supplied:'.length), value: { kind: 'text', text: supplyText } });
      canvas.notice = 'Input replacement added. Started tasks keep the input they already received.';
    });
  }

  function clearCache() {
    cancelDetails(); canvas.details = []; canvas.error = '';
    const keep = [...canvas.tasks.map((task) => task.id), ...canvas.sources.map((source) => source.id)];
    canvas.positions = Object.fromEntries(Object.entries(canvas.positions).filter(([id]) => keep.includes(id)));
    canvas.notice = 'Cached details and their layout cleared. Select a task to reload it. Drafts and accepted connections are unchanged.';
  }

  async function downloadResult(publication?: { id: string; bytes: number; name: string }) {
    const task = selectedTask, key = downloadKey;
    if (downloading || !key || !task || !workflow) return;
    download = new AbortController();
    const { signal } = download;
    canvas.error = '';
    try {
      const data = publication
        ? await client.downloadPublication(publication.id, publication.bytes, session.task_output_limit_bytes, signal)
        : await client.download(`/v1/workflows/${encodeURIComponent(workflow.id)}/tasks/${encodeURIComponent(task.id)}/result/content`, signal);
      if (signal.aborted || canvas.disposed || key !== downloadKey) return;
      const filename = publication
        ? `output-${publication.name.replace(/[^a-zA-Z0-9_-]/g, '_')}.bin`
        : `${task.definition.title}-result.txt`;
      saveBlob(filename, data);
    } catch (failure) {
      if (signal.aborted || canvas.disposed || key !== downloadKey) return;
      if (failure instanceof DaemonError && (failure.status === 403 || failure.status === 404)) {
        canvas.error = failure.message;
        await refreshReview(true);
      } else report(failure);
    } finally { if (!signal.aborted) download = undefined; }
  }
  function downloadOutput(id: string, bytes: number, name: string) {
    void downloadResult({ id, bytes, name });
  }
  const submitLabel = $derived.by(() => {
    if (canvas.target.kind === 'new') return 'Start workflow';
    const [task] = canvas.tasks;
    if (canvas.tasks.length !== 1 || task.version !== null || canvas.changes.length) return 'Apply changes';
    if (task.definition.corrective_of) return 'Run correction';
    return task.definition.inputs.context?.kind === 'task_output' ? 'Send follow-up' : 'Run task';
  });
  const lanes = $derived(executionLanes(workflow?.tasks ?? [], workflow?.updated_at ?? Date.now()));
  function taskLabel(id: string) {
    const node = graph.nodes.find(item => item.id === id);
    if (!node) return canvas.details.find(task => task.id === id)?.definition.title ?? 'Task outside this page';
    const peers = graph.nodes.filter(item => item.kind === node.kind);
    if (!peers.some(item => item.id !== id && item.label === node.label)) return node.label;
    const kind = node.kind === 'source' ? 'Input' : 'Task';
    return `${node.label} · ${kind} ${peers.indexOf(node) + 1}`;
  }
  function capabilityLabel(capability: TaskCapability) {
    const metadata = authoring(session, capability);
    const label = metadata?.label ?? capability.id;
    const kind = metadata?.category === 'process' && !hasWorkerCommand(metadata) ? ' · Process' : '';
    return `${label}${session.authoring.filter((item) => item.label === label).length > 1 ? ` · ${capability.id}` : ''}${kind}`;
  }
</script>

<svelte:window onkeydown={(event) => { if (event.key === 'Escape' && inputsOpen) { inputsOpen = false; event.preventDefault(); }
  if (event.key === 'Escape' && !event.defaultPrevented && event.target instanceof Node && inspector?.contains(event.target) && !(event.target instanceof HTMLSelectElement)) { event.preventDefault(); void closeInspector(); } }} />

{#snippet projectChooser()}
  {#if session.can_inspect_projects && canvas.target.kind === 'new'}
    {#if projectId || catalog.items.length || catalog.next_cursor || catalog.error}
      <ProjectChooser label="Workflow project" empty="No project" value={projectId ?? ''} {catalog}
        disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload}
        onchange={(id) => attempt(() => selectProject(canvas, catalog, id))} onpage={onprojectpage} />
      {#if canvas.tasks.length > 1}
        <p class="field-hint">This choice groups all draft tasks. Check file access separately on each task.</p>
      {/if}
    {:else if session.can_manage_projects}
      <button type="button" class="text-action" onclick={onprojects}>Attach a project folder</button>
    {/if}
  {/if}
{/snippet}

<section class="canvas-workspace" aria-label="Workflow workspace">
  <header class="canvas-toolbar">
    <div class="canvas-title">
      <p class="eyebrow" class:project-name={!!project}>{canvas.target.kind === 'new' ? 'Unsaved workflow' : session.daemon_name}{project ? ` · ${project.name}` : ''}</p>
      <h1>{workflow?.title ?? (canvas.title || 'New workflow')}</h1>
      {#if workflow?.review?.direction}
        <button class="text-action direction-link" onclick={openReview}>Review direction · {workflow.review.next_decision}</button>
      {/if}
    </div>
    <div class="canvas-toolbar-actions">
      <button class="quiet" onclick={() => openTask('workflow')}>Workflow</button>
      {#if workflow && session.can_use_methods && (!checkedPlan || canvas.pendingMethod || canvas.methodDraft)}
        <button onclick={() => { select('methods'); sheetOpen = true; if (inspector) inspector.scrollTop = 0; }}>Use method{canvas.pendingMethod ? ' · Reply unconfirmed' : canvas.methodDraft ? ' · Draft' : ''}</button>
      {/if}
      {#if workflow?.can_edit && !workflow.pause}
        <button onclick={() => control({ kind: 'wait', question: 'Paused by you.' })} disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} aria-label="Pause workflow">Pause<span class="pause-suffix"> workflow</span></button>
      {/if}
      {#if canAddTasks}
        <button data-add-task onclick={addTask} disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload}>New task</button>
        <div class="shared-inputs" onfocusout={(event) => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) inputsOpen = false; }}>
          <button aria-expanded={inputsOpen} onclick={() => inputsOpen = !inputsOpen} disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload}>Inputs</button>
          {#if inputsOpen}
            <div class="input-menu">
              <p>Connect these to one or more tasks. For one task, you can also use Attach file on its draft.</p>
              <button onclick={() => { inputsOpen = false; addText(); }}>Add text to canvas</button>
              <button onclick={() => { inputsOpen = false; attachFile(); }}>Add file to canvas…</button>
            </div>
          {/if}
        </div>
      {/if}
    </div>
  </header>
  {#if workflow && (needsNewGoal || workflow.pause)}
    <div class="workflow-pause" role="region" aria-label={needsNewGoal ? 'Planning stopped' : 'Workflow pause'}>
      <div>
        <strong>{needsNewGoal ? 'Planning stopped' : 'Workflow paused'}</strong>
        {#if workflow.pause}<p>{workflow.pause.question}</p>{/if}
        {#if needsNewGoal}
          {#if workflow.wait_question}<p>{readableReason(workflow.wait_question)}</p>{/if}
          <p>Start a new workflow with delegation and project checks enabled. Include any answer the planner needs in your goal.</p>
          {#if workflow.pause}<small>Resume only releases the pause.</small>{/if}
        {:else}
          <small>Entered work can still finish. Supplying input leaves this pause in place.</small>
          {#if workflow.wait_question}<p>Another hold will remain after resume. {workflow.wait_question}</p>{/if}
        {/if}
      </div>
      {#if workflow.can_edit && workflow.pause}
        {@const pause = workflow.pause}
        <button disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} onclick={() => control({ kind: 'resume', pause_generation: pause.generation })}>Resume workflow</button>
      {/if}
    </div>
  {:else if workflow?.wait_question}
    <div class="workflow-pause" role="region" aria-label="Workflow hold">
      <div><strong>Waiting for a decision</strong><p>{readableReason(workflow.wait_question)}</p></div>
      {#if workflow.can_edit}<button disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} onclick={() => control({ kind: 'continue' })}>Continue after review</button>{/if}
    </div>
  {/if}
  {#if canAuthor}
    <input bind:this={attachment} class="visually-hidden" tabindex="-1" aria-label="Attach text file" type="file" accept="text/*,.md,.toml,.json,.csv,.rs,.txt" onchange={(event) => { const file = event.currentTarget.files?.[0]; if (file) void captureFile(file, attachmentTarget); event.currentTarget.value = ''; }} />
  {/if}
  <div class="canvas-body" class:inspector-visible={canvas.inspector} class:sheet={canvas.inspector && sheetOpen}>
    {#if canvas.inspector}
      <aside class="canvas-inspector" class:composing aria-label="Selected item" tabindex="-1" bind:this={inspector}>
        <div class="inspector-top">
          <span class="eyebrow">{reviewing ? 'Review' : connection ? 'Connect' : edge ? 'Connection' : composing ? 'First task' : draftTask ? 'Unsaved task' : reading ? 'Result' : selectedTask || outside ? 'Task' : selectedSource || selectedNode?.kind === 'source' ? 'Input' : canvas.selected === 'methods' ? 'Methods' : 'Workflow'}</span>
          <button class="quiet sheet-toggle" aria-pressed={sheetOpen} onclick={() => sheetOpen = !sheetOpen}>{sheetOpen ? `Back to ${canvas.presentation}` : 'Expand details'}</button>
          <button class="quiet" aria-label="Close details" onclick={closeInspector}>×</button>
        </div>
        {#if backTo && !connection && !edge && !draftTask}
          <button class="text-action" onclick={() => openTask(backTo, true)}>Back to {taskLabel(backTo)}</button>
        {/if}
        {#if canAuthor && reviewing && review}
          {#if staleProjectDrawing}
            <p class="notice warning">The workflow changed during review. Refresh it before checking access again.</p>
            <button onclick={backToDraft}>Back to draft</button>
          {:else if project && project.id === review.projectId}
            {#if 'limits' in review.drawing.request && review.drawing.request.limits}
              {@const policy = review.drawing.request.limits}
              <p class="field-hint">{policy.tasks} tasks · {policy.model_batches} model batches · {executionTime(policy.active_execution_ms)}</p>
              <p class="field-hint">Task limits · {policy.concurrent_tasks} at once · {policy.tool_calls_per_task} tool calls per task</p>
            {/if}
            <ProjectReview {client} {session} {project} projects={catalog} sources={canvas.sources} details={canvas.details} label={taskLabel} drawing={review.drawing} {submitLabel}
              disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} {onerror} {onrefresh}
              onback={backToDraft} onconfirm={() => submit('send', review!)} />
          {:else}
            <p class="notice warning">Project unavailable. Check your access and review again.</p>
            <button onclick={backToDraft}>Back to draft</button>
          {/if}
        {:else if canAuthor && connection}
          <h2>{connection.order ? 'Run after…' : 'Connect to…'}</h2><p class="field-hint">From {taskLabel(connection.source)}</p>
          <label>Destination task<select value={connection.target} onchange={(event) => chooseDestination(event.currentTarget.value)}><option value="">Choose a task</option>{#each graph.nodes.filter((node) => node.kind === 'task' && node.id !== connection!.source && canChangeInputs(node.id)) as node (node.id)}<option value={node.id}>{taskLabel(node.id)}</option>{/each}</select></label>
          {#if graph.nodes.find((node) => node.id === connection!.source)?.kind === 'task' && !connection.order}
            <label class="checkbox-label"><input type="checkbox" bind:checked={connection.outcome} /> Use the outcome even if it fails</label>
            {#if !connection.outcome}<label>Result to use<select bind:value={connection.output}><option value="">Choose a result</option>{#each connectionPorts as port (port.name)}<option value={port.name} disabled={'available' in port && !port.available}>{port.label}{port.required ? '' : ' · May be absent'}</option>{/each}</select></label>{#if connectionPorts.find((port) => port.name === connection!.output)?.required === false}<label class="checkbox-label"><input type="checkbox" bind:checked={connection.optional} /> Continue if this optional result is absent</label>{/if}<p class="field-hint">Waits for a successful result. A failed task blocks this input.</p>{:else}<p class="field-hint">Receives the retained outcome after the source settles, including a failure report.</p>{/if}
          {/if}
          {#if connection.target && !connection.order && availableSlots.length > 1 || connection.target && !connection.order && !targetContract?.allows_additional_inputs && availableSlots.length === 1}<label>Connect as<select bind:value={connection.slot}><option value="">Choose an input</option>{#each availableSlots as slot (slot.name)}<option value={slot.name}>{slot.label}</option>{/each}</select></label>{/if}
          {#if connection.target && !targetContract && !connection.order}<p class="notice warning">Choose a model or agent for the destination task before connecting inputs.</p>{/if}
          {#if outputPlan && Object.keys(outputPlan).length > 1}<p class="notice">This task shares its {(session.task_output_limit_bytes / 1048576).toLocaleString()} MiB result allowance across these connections. {Object.entries(outputPlan).map(([name, output]) => `${sourcePorts(connection!.source).find((port) => port.name === name)?.label ?? name}: ${(output.max_bytes / 1024).toLocaleString()} KiB`).join('; ')}. Connect applies these limits to the unsaved task.</p>{/if}
          <button class="primary" onclick={confirmConnection} disabled={!connection.target}>Connect</button>
        {:else if edge}
          <h2>{taskLabel(edge.source)} → {taskLabel(edge.target)}</h2><p>{edge.label}</p>
          {#if !canChangeInputs(edge.target)}
            {#if captured?.restricted}
              <p>Access to this input is restricted.</p>
            {:else if captured}
              <h3>{captured.name ?? 'Input used at start'}</h3>
              {#if captured.text !== null}<pre>{captured.text}</pre>
              {:else if captured.kind === 'absent'}<p>This optional input was absent.</p>
              {:else}<p>The original input was captured when this task started.</p>{/if}
              {#if captured.text_truncated}<p>Only part of this input is shown.</p>{/if}
            {:else}
              <p class="field-hint">This connection is read-only. Check the task for available inputs.</p>
            {/if}
            {#if !captured?.restricted && (edge.binding?.kind === 'task_output' || edge.binding?.kind === 'settled_outcome' || !edge.input)}
              <button onclick={() => openTask(edge!.source, true, edge!.target)}>Read source · {taskLabel(edge.source)}</button>
            {/if}
            <button class="quiet" onclick={() => openTask(edge!.target, true)}>Back to {taskLabel(edge.target)}</button>
          {:else}
            <p class="field-hint">{edge.draft ? 'This connection has not been submitted.' : 'Changing this connection affects only work that has not started.'}</p>
            {#if edge.binding?.kind === 'task_output'}<button onclick={() => attempt(() => { const task = editable(edge!.target); if (edge!.input) task.definition.inputs[edge!.input] = { kind: 'settled_outcome', task: edge!.source }; synchronizeDependencies(task, edge!.source); edge = null; })}>Use the outcome even if it fails</button>{/if}
            <button class="danger" onclick={deleteEdge}>Remove connection</button>
          {/if}
        {:else if !canAuthor && (draftTask || selectedSource)}
          <p class="field-hint">This draft is retained. Editing is unavailable.</p>
          <pre>{draftTask?.definition.instructions ?? selectedSource?.text}</pre>
        {:else if draftTask}
          {#if selectedTask?.method_origin}
            <p class="field-hint">Only this workflow’s task will change. The shared method stays as saved.</p>
          {/if}
          <form onsubmit={(event) => { event.preventDefault(); void submit(); }}>
            <fieldset disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload}>
              <label>What should this task do?<textarea bind:this={instructionsElement} value={draftTask.definition.instructions} required maxlength="16384" rows="5" placeholder="Describe the work and what a useful result looks like." oninput={(event) => attempt(() => updateInstructions(canvas, draftTask!, event.currentTarget.value))}></textarea></label>
              {#if checkedPlan && draftTask.definition.corrective_of}
                <p class="field-hint">This correction keeps the same model, access, inputs and required results. Describe the fix for {contract?.label ?? draftTask.definition.capability.id}.</p>
                {#if draftTask.definition.outputs.project_check}<p class="notice">The project check must still pass.</p>{/if}
              {:else}
              <label class="model-assignment">Model or agent<select value={capabilityKey(draftTask.definition.capability)} onchange={(event) => attempt(() => { chooseCapability(draftTask!, session, event.currentTarget.value); pruneUnusedResults(draftTask!); oncapabilitychoice(draftTask!.definition.capability); })} required><option value="">Choose who does this task</option>{#each session.capabilities as capability (capabilityKey(capability))}<option value={capabilityKey(capability)}>{capabilityLabel(capability)}</option>{/each}</select></label>
              {#if contract?.category === 'model' && !contract.supports_tools && !contract.supports_actions}
                <p class="field-hint">This model can answer using the inputs you attach. It cannot run commands, edit files or propose follow-up tasks.</p>
              {/if}
              <button type="button" class="text-action" onclick={onmodels}>View models & agents</button>
              {#if contract?.category === 'model' || draftTask.definition.actions}
                <TaskPermissions definition={draftTask.definition} {session} firstTask={composing} steered={!!workflow?.review?.direction}
                  native={!projectId && (!draftTask.definition.execution || draftTask.definition.execution.kind === 'standalone')}
                  onchange={(definition) => attempt(() => updateDefinition(canvas, draftTask!, definition))} onerror={(message) => canvas.error = message} />
              {/if}
              {@render projectChooser()}
              {#if project}
                <TaskProject {project} projects={catalog} {session} definition={draftTask.definition} onchange={(definition) => attempt(() => updateDefinition(canvas, draftTask!, definition))} />
              {:else if projectId}
                <p class="notice warning">Project unavailable. <button type="button" onclick={() => onprojectpage()}>Refresh project choices</button></p>
              {/if}
              {#if projectChecksRequested(draftTask.definition) || checksAvailable}
                {@const checked = projectChecksRequested(draftTask.definition)}
                {@const issue = checkIssue(draftTask)}
                {@const linked = sourceEdges.some(edge => edge.binding?.kind === 'task_output' && edge.binding.output === 'project_check')}
                <label class="checkbox-label"><input type="checkbox" {checked} disabled={linked || !checked && !!issue} aria-describedby={checkHelp}
                  onchange={event => attempt(() => setProjectChecks(draftTask!, event.currentTarget))} /> Run project checks</label>
                <p id={checkHelp} class:field-hint={!checked || !issue} class:notice={checked && !!issue} class:warning={checked && !!issue} aria-live="polite">
                  {#if issue}{issue}
                  {:else}
                    {#if draftTask.definition.actions}
                      The final task can edit the project and must pass the checks. Choose “No project folder or tools” to keep the planner out of the folder.
                    {:else}
                      The model works on this task directly and can fix failed checks within the task limits.
                    {/if}
                    The worker image needs the Milkdrift project helper and a check program.
                  {/if}
                  {#if linked}Disconnect this result before turning checks off.{/if}
                </p>
              {/if}
              {#if canvas.target.kind === 'new' && contract?.category === 'model' && contract.supports_tools}
                {@const policy = canvas.limits ?? session.limits}
                <button type="button" class="text-action" onclick={() => select('workflow')}>Task limits · {policy.concurrent_tasks ?? '—'} at once · {policy.tool_calls_per_task ?? '—'} tool calls per task</button>
              {/if}
              {#if !session.capabilities.length}<p class="notice warning">This account has no available model or agent. Open the daemon setup instructions in Models & agents.</p>{:else if !contract && draftTask.definition.capability.id}<p class="notice warning">This selection’s input contract is unavailable. Refresh Models & agents; the draft is retained.</p>{/if}
              {#if contract}
                {#if hasWorkerCommand(contract)}
                  <WorkerCommand definition={draftTask.definition} limit={session.input_limit_bytes} connected={!!canvas.bindings[`${draftTask.id}:command`]}
                    onchange={(definition) => attempt(() => updateDefinition(canvas, draftTask!, definition))} />
                {/if}
                {#each contract.inputs.filter((slot) => slot.required && !(slot.name in draftTask!.definition.inputs) && !(slot.name === 'command' && hasWorkerCommand(contract))) as slot (slot.name)}
                  <p class="field-hint">Required input · {slot.label}</p>
                {/each}
                {#if canAddInput}
                  <div class="input-actions"><button type="button" onclick={() => addText(draftTask!.id)}>+ Add input</button><button type="button" class="quiet" onclick={() => attachFile(draftTask!.id)}>Attach file</button></div>
                {/if}
              {:else if !draftTask.definition.capability.id && session.capabilities.length}
                <p class="field-hint">Choose a model or agent to see which inputs it accepts.</p>
              {/if}
              {#if selectedEdges.length}<ul class="inspector-connections">{#each selectedEdges as input (input.id)}<li><button type="button" onclick={() => inspectEdge(input)}>{graph.nodes.find((node) => node.id === input.source)?.label}<small>{input.label}</small></button></li>{/each}</ul>{/if}
              <details>
                <summary>More actions</summary>
                <label class="canvas-task-title">Task title<input value={draftTask.definition.title} placeholder="Suggested from your instructions" maxlength="256" oninput={(event) => attempt(() => { updateDefinition(canvas, draftTask!, { ...draftTask!.definition, title: event.currentTarget.value }); draftTask!.titleEdited = true; })} /></label>
                {#if canAddInput}
                  <button type="button" onclick={() => addText(draftTask!.id, true)}>Wait for a required input</button>
                {/if}
                {#if graph.nodes.some((node) => node.kind === 'task' && node.id !== draftTask!.id)}
                  <label>Run after<select value="" onchange={(event) => { if (event.currentTarget.value) attempt(() => { draftTask!.explicitDependencies = [...new Set([...draftTask!.explicitDependencies, event.currentTarget.value])]; synchronizeDependencies(draftTask!); }); }}><option value="">Choose a prerequisite task</option>{#each graph.nodes.filter((node) => node.kind === 'task' && node.id !== draftTask!.id) as node (node.id)}<option value={node.id}>{taskLabel(node.id)}</option>{/each}</select></label>
                {/if}
                {#if draftTask.version === null && (draftTask.definition.outputs.command_results ||
                    (contract?.outputs.some(port => port.name === 'command_results') && hasCommandTool(draftTask.definition, project)))}
                  {@const linked = sourceEdges.some(edge => edge.binding?.kind === 'task_output' && edge.binding.output === 'command_results')}
                  <label class="checkbox-label"><input type="checkbox" checked={!!draftTask.definition.outputs.command_results} disabled={linked}
                    onchange={event => attempt(() => includeCommandOutput(draftTask!, event.currentTarget.checked))} /> Include last command output</label>
                  <p class="field-hint">Shares a short excerpt with result readers and reviewers. Check for sensitive output first.{linked ? ' Disconnect this result to turn sharing off.' : ''}</p>
                {/if}
                <label class="checkbox-label"><input type="checkbox" bind:checked={draftTask.definition.required} /> This task must succeed for the workflow to finish</label>
              </details>
              {/if}
              {#if draftTask.definition.corrective_of}
                <p class="field-hint">Corrects {taskLabel(draftTask.definition.corrective_of)}. The original outcome stays unchanged.
                  {#if !draftTask.definition.required}After a successful run, use the correction on the original task to satisfy its requirement.{/if}
                </p>
              {/if}
            </fieldset>
            {#if !composing || canvas.sources.length}
              <div class="inspector-footer"><button class="quiet" type="button" onclick={() => discardTask(draftTask!)} disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload}>Discard {draftTask.version === null ? 'task' : 'edit'}</button></div>
            {/if}
          </form>
        {:else if selectedTask}
          {#if !reading || workflow?.title !== selectedTask.definition.title}<h2>{selectedTask.definition.title}</h2>{/if}
          {#if outside}<p class="field-hint">This task is outside the current page. Open its page for task controls.</p>{/if}
          {@const executor = authoring(session, selectedTask.definition.capability)}
          <div class="task-summary"><span class="badge {selectedTask.state}">{stateLabel(selectedTask)}</span>
            <span class="assigned-model">{selectedTask.state === 'completed' && selectedTask.frozen?.entered ? 'Run by ' : ''}{executor && (!selectedTask.frozen || selectedTask.frozen.capability_generation === executor.generation) ? executor.label : selectedTask.definition.capability.id}</span>
          </div>
          {#if workflow}
            <ModelFollowUps task={selectedTask} {workflow} label={taskLabel} onselect={openTask} />
          {/if}
          {#if selectedTask.method_origin && workflow}
            <MethodOrigin origin={selectedTask.method_origin} {workflow} definition={selectedTask.definition} {session} onselect={select} />
          {:else}
            <ExecutionDetails definition={selectedTask.definition} {session} />
          {/if}
          {#if reading}
            {@const source = contextSource(selectedTask, workflow?.tasks ?? [])}
            {#if source}
              <p class="field-hint">Used {source.output === 'final_text' ? 'the answer' : 'the output'} from “{source.title}”.</p>
            {/if}
          {/if}
          {#if selectedTask.frozen && !selectedTask.frozen.entered && ['queued', 'running'].includes(selectedTask.state)}
            <p class="field-hint">Instructions and inputs are fixed. No external entry has been recorded. The daemon can continue this same task when eligible.</p>
          {/if}
          {#if canAddTasks && selectedTask.state === 'failed' && selectedTask.definition.actions && !selectedTask.frozen?.entered && contract && !contract.supports_actions}
            <p class="notice warning">This model cannot propose tasks. Choose Create correction, then turn off proposals in Tools & autonomy or choose another model. The failed task stays in the history.</p>
          {/if}
          {#if selectedTask.reason}
            <p class="notice {selectedTask.state === 'failed' ? 'error' : 'warning'}">
              {readableReason(selectedTask.reason, id => summary?.dependencies.includes(id) && workflow?.tasks.some(task => task.id === id) ? taskLabel(id) : undefined)}
            </p>
          {/if}
          {#if selectedTask.peer_recovery}
            <PeerRecovery evidence={selectedTask.peer_recovery} busy={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} onobserve={() => control({ kind: 'reconcile', task: selectedTask!.id })} />
          {/if}
          {#if selectedTask.stop_requested && selectedTask.state !== 'stopped'}<p class="field-hint">Stop requested. The daemon has not reported that this task stopped.</p>{/if}
          {#if !canReadSelected}
            <p class="task-instructions">{selectedTask.definition.instructions.slice(0, 700)}</p>
            {#if selectedTask.definition.instructions.length > 700}<details><summary>All instructions</summary><pre>{selectedTask.definition.instructions}</pre></details>{/if}
          {/if}
          {#if !needsNewGoal || !selectedTask.definition.actions?.require_project_check}
            <CommandResults task={selectedTask} />
          {/if}
          {#if selectedTask.result && result}
            {@const hasText = !selectedTask.result.text_unavailable && !!result.text}
            {@const outputs = selectedTask.result.outputs}
            {@const worker = selectedTask.result.project_worker}
            {@const limitNotice = modelLimitNotice(selectedTask.result, result)}
            {@const noAnswer = limitNotice && !outputs.final_text}
            {#if limitNotice}<p class="notice warning">{limitNotice}</p>{/if}
            {#if worker && selectedTask.definition.execution?.kind === 'bound'}
              <p class="field-hint">Selected Podman worker · {worker.capability} · generation {worker.generation} · {accessLabel(worker.access)} at <code>{worker.directory}</code> on {session.daemon_name}.
                {#if selectedTask.definition.execution.binding.tools.length && !selectedTask.definition.outputs.project_check}The model could call this tool. Selection alone does not confirm a call.{/if}</p>
            {/if}
            {#if canReadSelected}
              <div class="input-actions">
                <button onclick={() => { resultOpen = !resultOpen; if (resultOpen) sheetOpen = true; if (inspector) inspector.scrollTop = 0; }}>{reading ? 'Hide result' : noAnswer ? 'View response details' : 'Read result'}</button>
                {#if reading && hasText}<button disabled={downloading} onclick={() => downloadResult()}>Download result</button>{/if}
                {#if !outside && canAddTasks && hasDestination}<button onclick={() => beginConnection(selectedTask!.id)}>Use result</button>{/if}
              </div>
            {/if}
            {#if selectedTask.result.text_unavailable}
              <p class="notice warning">This result contains bytes that cannot be displayed as text.</p>
            {:else if !result.text}
              {#if !Object.keys(outputs).length}<p class="field-hint">No output is available to read or download.</p>{/if}
            {:else if reading}
              <pre class="result-content" data-testid="result-output">{result.text}</pre>
              {#if result.truncated}<p class="notice">Preview only. Download the result to read the remaining text.</p>{/if}
            {:else if !noAnswer}
              <p class="result-preview">{result.text.slice(0, 180)}{result.text.length > 180 || result.truncated ? '…' : ''}</p>
            {/if}
            {#if canReadSelected}
              {#if selectedTask.definition.corrective_of}
                <button class="text-action" onclick={() => openTask(selectedTask!.definition.corrective_of!, true, canvas.selected)}>View original · {taskLabel(selectedTask.definition.corrective_of)}</button>
              {/if}
              {#each corrections.filter(hasOutput) as related (related.id)}
                {@const other = resultPreview(related.result!)}
                {@const correctionNotice = modelLimitNotice(related.result!, other)}
                <details class="compare">
                  <summary>Compare with correction · {taskLabel(related.id)}</summary>
                  <p class="field-hint">The answer above stays unchanged. Open the correction to follow up on it instead.</p>
                  {#if correctionNotice}<p class="notice warning">{correctionNotice}</p>{/if}
                  {#if other.text && !related.result?.text_unavailable && (!correctionNotice || related.result?.outputs.final_text)}<pre class="result-content">{other.text}</pre>{/if}
                  {#if other.truncated}<p>Preview only. Open the correction to download it.</p>{/if}
                  <button onclick={() => openTask(related.id, true, canvas.selected)}>Open correction · {taskLabel(related.id)}</button>
                </details>
              {/each}
              {#if corrections.some(task => !hasOutput(task)) || (workflow && canvas.details.length < workflow.task_count)}
                <p class="field-hint">Only loaded corrections with readable results can be compared here.</p>
              {/if}
              {#if canAddTasks && followUpOutput && models.length}
                {@const disabled = canvas.busy || !!canvas.pending || !!canvas.pendingUpload}
                <div class="follow-up">
                  <p>Use {followUpOutput === 'final_text' ? 'the answer' : followUpOutput.replaceAll('_', ' ')}{corrections.some(hasOutput) ? ' from “' + taskLabel(selectedTask.id) + '”' : ''} as input to a new task.</p>
                  {#if previousModel}
                    <button class="primary" {disabled} onclick={() => followUp(previousModel!)}>Follow up on this answer</button>
                  {:else}
                    <label>Follow up with<select {disabled} value="" onchange={(event) => {
                      const choice = models.find((model) => capabilityKey(model) === event.currentTarget.value);
                      if (choice) void followUp(choice);
                    }}><option value="">Choose a model</option>{#each models as model (capabilityKey(model))}<option value={capabilityKey(model)}>{capabilityLabel(model)}</option>{/each}</select></label>
                  {/if}
                </div>
              {/if}
              {#if canSetupReview}
                <button class="text-action" disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload || canvas.capacityBlocked} onclick={setupReview}>Set up ongoing review</button>
              {/if}
            {/if}
            {#if reading}
              {#if Object.keys(outputs).length}
                {#if hasText}
                  <details><summary>Individual outputs</summary>
                    <OutputDownloads {outputs} disabled={downloading} ondownload={downloadOutput} />
                  </details>
                {:else}
                  <OutputDownloads {outputs} disabled={downloading} ondownload={downloadOutput} />
                {/if}
              {/if}
            {/if}
            {#if canReadSelected}
              <details><summary>Instructions</summary><p class="task-instructions">{selectedTask.definition.instructions}</p></details>
            {/if}
            {#if reading}
              {#if result.evidence || selectedTask.result.text_truncated && !result.truncated}
                <details><summary>Response details</summary>
                  {#if result.evidence}<pre>{result.evidence}</pre>{/if}
                  {#if selectedTask.result.text_truncated}<p class="field-hint">Download the result for all response details.</p>{/if}
                </details>
              {/if}
            {/if}
          {:else if selectedTask.result_restricted}<p class="notice warning">This connection cannot read the retained result.</p>
          {:else if selectedTask.state === 'running' && selectedTask.frozen?.entered && !selectedTask.stop_requested}
            <p class="field-hint">Waiting for the task to finish. You can leave this view and return for the result.</p>
          {:else if !selectedTask.peer_recovery?.missing_content}<p class="field-hint">No result has been retained yet.</p>{/if}
          {#if selectedEdges.length}<h3>Inputs & prerequisites</h3><ul class="inspector-connections">{#each selectedEdges as input (input.id)}<li><button onclick={() => inspectEdge(input)}>{graph.nodes.find((node) => node.id === input.source)?.label}<small>{input.label}</small></button></li>{/each}</ul>{/if}
          {#if fixedByReview(selectedTask.id)}
            <p class="field-hint">This task is protected or was carried forward. Review the direction before changing it.</p>
          {/if}
          {#if !outside && (canAuthor || workflow?.can_stop)}
            <div class="inspector-actions">
              {#if canAddTasks && !fixedByReview(selectedTask.id) && selectedTask.state === 'queued' && selectedTask.started_at === null}
                <button onclick={() => attempt(() => editable(selectedTask!.id))}>Edit task</button>
                <button class="danger" onclick={() => stage({ kind: 'remove', task: selectedTask!.id, expected_version: selectedTask!.version })}>Remove unstarted task</button>
              {/if}
              {#if workflow?.can_stop && ['queued', 'running', 'uncertain'].includes(selectedTask.state)}
                <button class="danger" disabled={selectedTask.stop_requested || canvas.busy || !!canvas.pending || !!canvas.pendingUpload} onclick={() => control({ kind: 'stop', task: selectedTask!.id })}>Request stop</button>
              {/if}
              {#if canAuthor && (!checkedPlan || !selectedTask.definition.actions && selectedTask.definition.required && ['failed', 'stopped'].includes(selectedTask.state))}
                <button onclick={() => createCorrection(selectedTask!)}>Create correction</button>
                {#if !fixedByReview(selectedTask.id) && ['failed', 'stopped'].includes(selectedTask.state)}
                  <button onclick={() => { correctionOpen = !correctionOpen; correction = corrections.length === 1 ? corrections[0].id : ''; redirectChoices = []; }}>Use correction for future work</button>
                {/if}
              {/if}
            </div>
          {/if}
          {#if canAuthor && correctionOpen && !corrections.length}
            <p class="field-hint">No successful correction is loaded. Create a correction or load the page with the completed task.</p>
          {:else if canAuthor && correctionOpen}
            <label>Successful correction<select bind:value={correction}>
              <option value="">Choose completed corrective work</option>
              {#each corrections as task (task.id)}<option value={task.id}>{taskLabel(task.id)}</option>{/each}
            </select></label>
            <p class="field-hint">The correction can satisfy the original task’s requirement. Its recorded outcome and started inputs stay unchanged.</p>
            {#if checkedPlan}
              {#if missingConsumers}
                <p class="notice warning">Load all task pages before using this correction. Every waiting task that needs the original result must receive the correction.</p>
              {:else if redirectCandidates.length}
                <p class="field-hint">These waiting tasks will receive the corrected result.</p>
                <ul>{#each redirectCandidates as candidate (candidate.key)}
                  <li>{candidate.label} · {candidate.redirect.input}</li>
                {/each}</ul>
              {/if}
            {:else}
              {#if redirectCandidates.length}<p class="field-hint">Select future tasks to receive the correction’s result.</p>{/if}
              {#each redirectCandidates as candidate (candidate.key)}
                <label class="checkbox-label">
                  <input type="checkbox" checked={redirectChoices.includes(candidate.key)}
                    onchange={event => redirectChoices = event.currentTarget.checked
                      ? [...redirectChoices, candidate.key] : redirectChoices.filter(key => key !== candidate.key)} />
                  {candidate.label}
                </label>
              {/each}
              {#if workflow && canvas.details.length < workflow.task_count}
                <p class="notice warning">Only loaded future consumers are listed. Load other pages to select additional consumers.</p>
              {/if}
            {/if}
            <button disabled={!correction || !!missingConsumers} onclick={adoptCorrection}>Use selected correction</button>
          {/if}
          {#each workflow?.admissions.filter((admission) => admission.task_id === selectedTask!.id && (admission.review_required || admission.status === 'rejected')) ?? [] as admission (admission.task_id)}
            <div class="notice warning">
              <h3>Follow-up proposal needs review</h3>
              {#if admission.review_required}
                <p>This planner predates the upgrade. Its proposal stays on hold until you review it.</p>
              {/if}
              {#if admission.reason}<p>{admission.reason}</p>{/if}
              {#if canAuthor && !checkedPlan}
                <p class="field-hint">Add the tasks and connections you want to keep. Dismiss this proposal in the same submission. Any separate pause stays in place.</p>
                <button onclick={() => stage({ kind: 'dismiss_admission', task: admission.task_id })}>Dismiss reviewed proposal</button>
              {/if}
            </div>
          {/each}
          <details><summary>Timing & history</summary><dl class="facts"><dt>Inputs fixed at start</dt><dd>{selectedTask.started_at === null ? 'Not started' : timeLabel(selectedTask.started_at)}</dd><dt>External entry</dt><dd>{selectedTask.frozen?.entered ? 'Entry recorded. Check the outcome separately.' : 'No entry recorded'}</dd><dt>Settled</dt><dd>{selectedTask.ended_at === null ? 'No settlement recorded' : timeLabel(selectedTask.ended_at)}</dd></dl>{#if selectedTask.definition.corrective_of}<p>Corrects {taskLabel(selectedTask.definition.corrective_of)}</p>{/if}{#if selectedTask.origin}<p>Created by a follow-up proposal from {taskLabel(selectedTask.origin.task_id)}.</p>{/if}</details>
          {#if selectedTask.frozen}
            <details>
              <summary>Inputs used at start</summary>
              {#each Object.entries(selectedTask.frozen.inputs) as [name, input] (name)}
                {@const binding = selectedTask.definition.inputs[name]}
                <h3>{input.name ?? 'Captured input'}</h3>
                {#if input.restricted}
                  <p>Access restricted.</p>
                {:else}
                  {#if binding?.kind === 'task_output' && workflow?.tasks.some(task => task.id === binding.task)}
                    <p class="field-hint">{taskLabel(binding.task)} · {binding.output === 'final_text' ? 'Answer text' : binding.output}</p>
                  {/if}
                  {#if input.text !== null}<pre>{input.text}</pre>{:else}<p>{input.kind === 'absent' ? 'Explicitly absent' : 'Captured immutable input'}</p>{/if}
                  {#if input.text_truncated}<p class="field-hint">Bounded preview. The complete captured bytes are unchanged.</p>{/if}
                {/if}
              {/each}
            </details>
          {/if}
          <details><summary>Technical diagnostics</summary><dl class="facts"><dt>Task</dt><dd data-testid="task-id">{selectedTask.id}</dd><dt>Version</dt><dd>{selectedTask.version}</dd>{#if selectedTask.reason}<dt>Daemon reason</dt><dd>{selectedTask.reason}</dd>{/if}<dt>Result digest</dt><dd>{selectedTask.result?.digest ?? 'No result'}</dd></dl></details>
        {:else if selectedSource}
          <h2>{selectedSource.label}</h2>
          {#if selectedSource.value?.kind === 'uploaded'}<p class="field-hint">A captured file. This does not grant access to the daemon’s filesystem.</p>{:else}<label>Input text<textarea disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} value={selectedSource.text} rows="7" maxlength={session.input_limit_bytes} oninput={(event) => attempt(() => { updateSource(canvas, selectedSource!, event.currentTarget.value, session.input_limit_bytes); })}></textarea></label><label class="checkbox-label"><input type="checkbox" disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} checked={selectedSource.deferred} onchange={(event) => attempt(() => { updateSource(canvas, selectedSource!, selectedSource!.text, session.input_limit_bytes, event.currentTarget.checked); })} /> Supply this input later</label>{/if}
          <button onclick={() => beginConnection(selectedSource!.id)}>Connect to…</button>
          {#if sourceEdges.length}<h3>Used by</h3>{#each sourceEdges as item (item.id)}<button class="connection-row" onclick={() => select(item.target)}>{taskLabel(item.target)}</button>{/each}{:else}<p class="field-hint">Not connected yet. Connect it to the task that should receive it.</p><button class="quiet" disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} onclick={() => attempt(() => { assertEditable(canvas); const id = selectedSource!.id; canvas.sources = canvas.sources.filter((source) => source.id !== id); delete canvas.positions[id]; for (const key of Object.keys(canvas.bindings)) if (canvas.bindings[key] === id) delete canvas.bindings[key]; canvas.inspector = false; })}>Discard input</button>{/if}
        {:else if selectedNode?.kind === 'source'}
          <h2>{selectedNode.label}</h2><p>{selectedNode.detail}</p>
          {#if sourceEdges[0]}{@const item = sourceEdges[0]}{@const task = canvas.details.find((task) => task.id === item.target)}{@const binding = item.binding}{@const captured = item.input ? binding?.kind === 'supplied' ? (workflow?.supplied_inputs?.[binding.name] ?? task?.supplied_inputs?.[binding.name])?.value : task?.inline_inputs?.[item.input]?.value : null}{#if captured?.text}<pre>{captured.text}</pre>{:else if binding?.kind === 'inline' && binding.value.kind === 'text'}<pre>{binding.value.text}</pre>{/if}{/if}
          <h3>Used by</h3>{#each sourceEdges as item (item.id)}<button class="connection-row" onclick={() => select(item.target)}>{taskLabel(item.target)}</button>{/each}
          {#if canAuthor && canvas.selected.startsWith('supplied:')}
            <h3>Supply input</h3><p class="field-hint">Changes apply to future starts. Tasks that already started keep their captured input.</p>
            {@const suppliedName = canvas.selected.slice('supplied:'.length)}
            {@const consumers = canvas.details.filter((task) => task.started_at === null && task.state === 'queued' && Object.values(task.definition.inputs).some((input) => input.kind === 'supplied' && input.name === suppliedName))}
            {#if supplyWait}
              <p class="field-hint" role="status">{supplyWait}</p>
            {:else}
              <p class="field-hint">Affected future tasks: {consumers.map((task) => task.definition.title).join(', ') || 'None'}.</p>
            {/if}
            <label>Replacement text<textarea disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} bind:value={supplyText} maxlength={session.input_limit_bytes} rows="4"></textarea></label>
            <button disabled={!!supplyWait || canvas.busy || !!canvas.pending || !!canvas.pendingUpload} onclick={supplyShared}>Supply input</button>
          {/if}
        {:else if outside}
          {#if point?.error && point.key === pointKey}
            <p class="notice warning" role="alert">{point.error}</p>
            <button onclick={() => retryPoint = !retryPoint}>Retry task</button>
          {:else}<p role="status">Loading the selected task…</p>{/if}
        {:else if selectedNode?.kind === 'boundary'}<h2>Task outside this page</h2><p class="field-hint">Check other task pages for this connection. The source may be outside retained history.</p>
        {:else if canvas.selected === 'methods' && workflow && session.can_use_methods}
          <MethodUses {client} {session} {workflow} details={canvas.details} {taskLabel} {onerror} {onrefresh} onlibrary={onmethods} onselect={select}
            disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload || canvas.capacityBlocked}
            bind:draft={canvas.methodDraft} bind:pending={canvas.pendingMethod} />
        {:else if canvas.selected === 'workflow'}
          <h2>{workflow?.title ?? 'New workflow'}</h2>
          {#if canvas.target.kind === 'new' && canAuthor}
            <label>Workflow name<input disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} bind:value={canvas.title} placeholder="Suggested from the first task" maxlength="256" /></label>
            {@render projectChooser()}
            <label class="checkbox-label"><input type="checkbox" disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} bind:checked={canvas.finishWhenSettled} /> Finish when required work settles</label>
            <fieldset disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload}>
              <legend>Task limits</legend>
              {#if canvas.limits}
                <p class="field-hint">These totals cover the whole workflow, including reviews and failed tasks. Increasing them later requires renewal permission.</p>
                <label>Tasks<input type="number" required min="1" step="1" bind:value={canvas.limits.tasks} /></label>
                <label>Model batches<input type="number" required min="1" step="1" bind:value={canvas.limits.model_batches} /></label>
                <label>Execution time (ms)<input type="number" required min="1" step="1" bind:value={canvas.limits.active_execution_ms} /></label>
                <WorkflowTaskLimits bind:limits={canvas.limits} />
                <button class="quiet" onclick={() => canvas.limits = null}>Use daemon defaults</button>
              {:else}
                <p class="field-hint">{session.limits.tasks} tasks · {session.limits.model_batches} model batches · {executionTime(session.limits.active_execution_ms)}</p>
                <p>{session.limits.concurrent_tasks} at once · {session.limits.tool_calls_per_task} tool calls per task</p>
                <button onclick={() => canvas.limits = copy(session.limits)}>Customize task limits</button>
              {/if}
              {#if canvas.tasks.some(task => task.id === returnTask)}
                <button class="primary" onclick={() => { select(returnTask); void tick().then(() => instructionsElement?.focus()); }}>Back to task</button>
              {/if}
            </fieldset>
          {:else if canvas.target.kind === 'new'}
            <p class="field-hint">Workflow creation is unavailable. Your draft is retained.</p>
          {:else if workflow}
            {@const disabled = canvas.busy || !!canvas.pending || !!canvas.pendingUpload}
            <span class="badge {workflow.state}">{workflow.state}</span>
            {#if project}
              <p>Project · {project.name}</p>
              <p class="field-hint">{project.folder}</p>
            {:else if session.can_manage_projects && workflow.can_edit}
              <button type="button" class="text-action" onclick={onprojects}>Group with a project</button>
            {/if}
            {#if workflow.pause}<p class="notice warning">{workflow.pause.question}</p>{/if}
            <div class="inspector-actions">
              {#if canAuthor}
                <button disabled={!!workflow.pause || disabled} onclick={() => pauseOpen = !pauseOpen}>Wait for a decision</button>
                {#if !checkedPlan && !workflow.review?.direction}<button {disabled} onclick={() => stage({ kind: 'finish' })}>Finish when work settles</button>{/if}
              {/if}
              <button onclick={onrefresh}>Refresh</button>
            </div>
            {#if canAuthor && pauseOpen}
              <label>What needs a decision?<textarea bind:value={waitQuestion} rows="3" maxlength="4096"></textarea></label>
              <button disabled={!waitQuestion.trim() || disabled} onclick={() => { void control({ kind: 'wait', question: waitQuestion }); pauseOpen = false; }}>Wait for this decision</button>
            {/if}
            {#if checkedPlan}
              <p class="field-hint">This plan requires a passing project check. Correct a failed task with the same access and inputs. For a different plan, start a new workflow.</p>
            {:else if workflow.review || canvas.guide}
              <WorkflowReview bind:this={reviewPanel} fromAnswer={backTo} {workflow} {session} {client} {disabled} {onerror} onrefresh={refreshReview}
                details={canvas.details} capacityBlocked={canvas.capacityBlocked} bind:draft={canvas.guide}
                onguide={control} />
            {/if}
            <WorkflowSpending {workflow} {disabled} capacityBlocked={canvas.capacityBlocked}
              staged={canvas.changes.find(change => change.kind === 'set_limits')?.limits}
              bind:limits bind:renewal={canvas.renewal} receipt={canvas.renewalReceipt}
              onlimits={(limits) => stage({ kind: 'set_limits', limits })}
              onrenew={(draft) => control({ kind: 'renew', renewal: copy(draft.request) }, draft.generation)} />
          {:else}
            <p class="field-hint">Loading workflow…</p>
          {/if}
          {#if canAuthor}<p class="field-hint">The canvas holds up to 32 changes, 2 MiB of draft content and 200 loaded task details. Drafts live only in this authenticated browser session.</p>{/if}
          {#if canvas.details.length}<button class="quiet" onclick={clearCache}>Clear cached details</button>{/if}
        {:else if !loading && workflow && canvas.selected && !selectedNode}
          <p class="field-hint">The selection is outside this page or retained history. Select a current card to inspect it.</p>
        {:else}<p class="field-hint">{loading ? 'Loading task details…' : 'Select a card on the canvas.'}</p>{/if}
      </aside>
    {/if}
    <div class="canvas-view" bind:this={view}>
      <div class="canvas-view-tabs" aria-label="Task presentation"><button aria-pressed={canvas.presentation === 'canvas'} onclick={() => canvas.presentation = 'canvas'}>Canvas</button><button aria-pressed={canvas.presentation === 'list'} onclick={() => canvas.presentation = 'list'}>List</button><button aria-pressed={canvas.presentation === 'timeline'} onclick={() => canvas.presentation = 'timeline'}>Timeline</button></div>
      {#if canvas.presentation === 'canvas'}<WorkflowCanvas {canvas} canAuthor={canAddTasks} nodes={graph.nodes} edges={graph.edges} onselect={activate} onconnect={beginConnection} ondropfile={(file, target) => captureFile(file, target)} onedge={inspectEdge} />
      {:else if canvas.presentation === 'list'}<div class="canvas-list" role="region" aria-label="Tasks and inputs">{#each graph.nodes as node (node.id)}<article><button class="list-node" aria-pressed={canvas.selected === node.id} onclick={(event) => activate(node.id, event.currentTarget)}><strong>{node.label}</strong><span class="badge {node.state}">{node.draft ? 'Unsaved' : node.status ?? node.state}</span><p>{node.detail}</p></button>{#if canAddTasks && node.kind !== 'boundary'}<button class="quiet" onclick={() => beginConnection(node.id)}>Connect to…</button>{/if}</article>{/each}<h2>Connections</h2>{#each graph.edges as item (item.id)}<button onclick={() => inspectEdge(item)}>{taskLabel(item.source)} → {taskLabel(item.target)} · {item.label}</button>{/each}</div>
      {:else}<div class="canvas-timeline" role="region" aria-label="Recorded task lifetimes"><p class="field-hint">Recorded starts to settlements, including preparation and waiting before entry. A start fixes inputs. Check entry separately.</p>{#each lanes as lane (lane.task.id)}<div class="execution-row"><button class="quiet execution-label" onclick={(event) => activate(lane.task.id, event.currentTarget)}>{taskLabel(lane.task.id)}</button><div class="execution-track"><button class="execution-bar" class:open={lane.task.ended_at === null} style={`left:${lane.left}%;width:${Math.max(.5, lane.width)}%`} aria-label={`${taskLabel(lane.task.id)}: start recorded ${timeLabel(lane.task.started_at)}, ${lane.task.entered ? 'external entry recorded' : 'no external entry recorded'}, ${lane.task.ended_at === null ? 'no end recorded' : `ended ${timeLabel(lane.task.ended_at)}`}`} onclick={(event) => activate(lane.task.id, event.currentTarget)}></button></div></div>{:else}<p>No recorded starts on this page.</p>{/each}</div>{/if}
      {#if !graph.nodes.length}
        <div class="canvas-empty">
          <span aria-hidden="true">✦</span>
          {#if workflow}
            <h2>{workflow.expired_tasks && !workflow.task_count ? 'No retained tasks' : 'No tasks on this page'}</h2>
          {:else}
            <h2>{canvas.target.kind === 'existing' ? 'Loading workflow…' : 'Give your first task some space'}</h2>
          {/if}
          {#if canAddTasks}<p>Describe the work. Connect inputs when you need them.</p><button class="primary" onclick={addTask}>Add a task</button>{/if}
        </div>
      {/if}
      {#if graph.truncated}<p class="graph-boundary">This drawing exceeds the 600-card or 1,024-connection display bound. Refine the loaded page before editing; undisplayed connections are retained.</p>{/if}
      {#if workflow && workflow.task_count > workflow.tasks.length}
        <div class="graph-boundary">
          <span>Showing {workflow.tasks.length} of {workflow.task_count} {workflow.expired_tasks ? 'retained tasks' : 'tasks'}. Off-page connections stay intact.</span>
          {#if outside && !canvas.inspector}<button data-return-task onclick={() => openTask(canvas.selected)}>View selected task</button>{/if}
          <button onclick={() => onpage()}>First task page</button>
          {#if workflow.next_task_cursor}<button onclick={() => onpage(workflow!.next_task_cursor!)}>Next task page</button>{/if}
        </div>
      {/if}
    </div>
  </div>
  <footer class="canvas-status">
    <div aria-live="polite">
      {#if workflow}
        <span class="status-dot" aria-hidden="true"></span>
        <span>{workflow.state} · {taskCountLabel(workflow)}{#if workflow.pause} · Paused{:else if !workflow.wait_question && onlyTask?.reason} · {readableReason(onlyTask.reason)}{/if}</span>
      {:else}<span>Unsaved · Nothing runs until you start the workflow</span>{/if}
      {#if canvas.notice}<span>{canvas.notice}</span>{/if}
    </div>
    {#if onlyTask && !canvas.inspector && !hasChanges(canvas)}
      <button class:primary={canReadOnlyResult} onclick={() => openTask(onlyTask!.id, canReadOnlyResult)}>{canReadOnlyResult ? 'Read result' : 'View task'}</button>
    {/if}
    {#if hasChanges(canvas) && !canvas.pending && !reviewing}
      <div class="drawing-actions">
        {#if !composing}<span>{changeCount(canvas)} unsaved {changeCount(canvas) === 1 ? 'change' : 'changes'}</span>{/if}
        <button class="quiet" disabled={canvas.busy || !!canvas.pendingUpload} onclick={ondiscard}>{composing ? 'Discard draft' : 'Discard drawing'}</button>
        {#if canAuthor}<button class="primary" disabled={canvas.busy || canvas.conflict || staleProjectDrawing || !!canvas.pendingUpload || !changeCount(canvas)} onclick={() => submit()}>{canvas.busy ? 'Submitting…' : needsPreview ? 'Review project access' : submitLabel}</button>{/if}
      </div>
    {/if}
  </footer>
  {#if canvas.changes.length}<details class="drawing-review"><summary>Changes to apply ({changeCount(canvas)})</summary><ul>{#each canvas.tasks as task (task.id)}<li>{task.version === null ? 'Add' : 'Edit'} {task.definition.title || 'New task'} · {Object.keys(task.definition.inputs).length} inputs</li>{/each}{#each canvas.changes as change, index (index)}<li>{change.kind === 'set_limits' ? 'Update workflow limits' : change.kind === 'bind_input' ? 'Supply input for future tasks' : change.kind === 'adopt_correction' ? `Use ${taskLabel(change.correction)} for ${taskLabel(change.task)}` : change.kind.replaceAll('_', ' ')}{'task' in change && change.kind !== 'adopt_correction' ? `: ${taskLabel(change.task)}` : ''}<button class="quiet" disabled={canvas.busy || !!canvas.pending || !!canvas.pendingUpload} onclick={() => { clearFeedback(); canvas.changes = canvas.changes.filter((_, at) => at !== index); }}>Undo</button></li>{/each}</ul></details>{/if}
  {#if canvas.conflict || staleProjectDrawing}
    <div class="notice warning canvas-message" role="alert">
      {canvas.error || 'The workflow changed. Your edits are still here. Review the current tasks before submitting.'}
      <button disabled={canvas.busy} onclick={refreshConflict}>Refresh workflow for review</button>
    </div>
  {:else if canvas.error}
    <p class="notice error canvas-message" role="alert">{canvas.error}</p>
  {/if}
  {#if canvas.pending && canvas.busy}
    <p class="notice canvas-message" role="status">Waiting for the daemon’s reply…</p>
  {:else if canvas.pending}
    <div class="notice warning canvas-message">
      {#if pendingControl?.kind === 'guide'}
        <p>Decision unconfirmed · {decisionLabels[pendingControl.decision.kind]}. Find the receipt for {canvas.pending.request.request_id}. Only this reviewed decision will be replayed.</p>
      {:else if pendingControl?.kind === 'renew'}
        <p>The renewal may have been accepted. Find its receipt before replaying. Your drawing stays separate.</p>
      {:else}
        <p>{canvas.pending.control ? 'The control reply is unconfirmed. Its exact request is retained; your drawing has not been submitted.' : 'The reply is unconfirmed. Its exact destination and drawing are retained.'}</p>
      {/if}
      <button disabled={canvas.busy} onclick={() => submit('receipt')}>Find submission receipt</button>
      {#if canSend(pendingControl)}
        <button disabled={canvas.busy} onclick={() => submit('replay')}>Replay exact submission</button>
      {/if}
    </div>
  {/if}
  {#if canvas.pendingUpload && !canvas.busy}
    <div class="notice warning canvas-message">
      <p>The file capture reply is unconfirmed.</p>
      {#if canAuthor}<button disabled={canvas.busy} onclick={() => captureFile()}>Retry exact upload</button>{/if}
    </div>
  {/if}
</section>
