<script lang="ts">
  import type { TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import { authoring, capabilityKey, copy } from '../lib/canvas';
  import { checkDeclaration, projectChecksRequested } from '../lib/command-results';
  import { effectLabel } from '../lib/review';
  import { hasWorkerCommand } from '../lib/task-input';
  let { definition, session, onchange, onerror, native = true, steered = false, firstTask = false }: {
    definition: TaskDefinitionDto; session: TaskSessionDto; native?: boolean; steered?: boolean; firstTask?: boolean;
    onchange: (definition: TaskDefinitionDto) => void; onerror: (message: string) => void;
  } = $props();
  const contract = $derived(authoring(session, definition.capability));
  const canPropose = $derived(contract?.supports_actions === true && !steered);
  const offerDelegation = $derived(firstTask && canPropose);
  const checking = $derived(projectChecksRequested(definition));
  const directOnly = $derived(checking && !offerDelegation && !definition.actions);
  const help = $props.id();
  const processes = $derived(session.authoring.filter(item => item.category === 'process'));
  const canAddProcess = $derived(contract?.supports_tools && processes.length > 0);
  const canAddFolder = $derived(contract?.supports_file_tools && session.filesystem_roots.length > 0);
  const selectedProcesses = $derived(definition.tools.filter(tool => tool.kind === 'process'));
  const folderControls = $derived(native && (canAddFolder || definition.paths.length > 0));
  const processControls = $derived(native && (canAddProcess || selectedProcesses.length > 0));
  const proposalOptions = $derived(!offerDelegation && (canPropose || definition.actions !== null));
  const hasOptions = $derived(proposalOptions || folderControls || processControls);
  const permissions = $derived.by(() => {
    const summary: string[] = [];
    if (native) {
      for (const path of definition.paths) {
        const action = !canAddFolder ? 'Unavailable folder' : path.write ? 'Can change files in' : 'Can read files in';
        summary.push(`${action} ${path.path}`);
      }
      for (const tool of selectedProcesses) {
        const choice = authoring(session, tool.capability);
        summary.push(canAddProcess && choice ? `Can run ${choice.label}` : `Unavailable tool · ${choice?.label ?? tool.capability.id}`);
      }
      if (!summary.length) summary.push(offerDelegation ? 'No tools for this task' : 'No tools');
    }
    if (offerDelegation || checking) return summary.join(' · ');
    if (!definition.actions) summary.push(steered ? 'No task proposals' : 'Manual follow-up only');
    else if (!canPropose) summary.push('Proposals unavailable');
    else {
      summary.push('Accepted proposals can run automatically');
      if (definition.actions.automatic_repair) summary.push('Automatic format retries');
    }
    return summary.join(' · ');
  });
  let root = $state('');
  let folder = $state('');
  let access = $state('read');
  let process = $state('');
  function change(update: (next: TaskDefinitionDto) => void) { const next = copy(definition); update(next); onchange(next); }
  function setProposals(enabled: boolean) {
    change(next => {
      // The planner requests a check. Only the task that runs it declares the receipt.
      next.actions = enabled ? { automatic_repair: offerDelegation } : null;
      if (!checking) return;
      if (next.actions) {
        next.actions.require_project_check = true;
        delete next.outputs.project_check;
      } else next.outputs.project_check = checkDeclaration();
    });
  }
  function addFolder() {
    const selected = session.filesystem_roots?.find((item) => item.path === root);
    const parts = folder.split(/[\\/]/);
    if (!selected || parts.some((part) => part === '..' || part === '.') || folder.startsWith('/') || folder.includes('\\')) { onerror('Choose an available folder and a relative subfolder without parent-directory navigation.'); return; }
    if (access === 'write' && !selected.write || access === 'read' && !selected.read) { onerror('That access is not available for this folder.'); return; }
    if (definition.paths.length >= 32) { onerror('This task has reached its limit of 32 native folders.'); return; }
    const additions = Number(selected.read && !definition.tools.some((tool) => tool.kind === 'read_file')) + Number(access === 'write' && !definition.tools.some((tool) => tool.kind === 'write_file'));
    if (definition.tools.length + additions > 32) { onerror('Remove a tool before enabling more file access. This task already uses its tool allowance.'); return; }
    const path = folder ? `${root.replace(/\/$/, '')}/${parts.filter(Boolean).join('/')}` : root;
    change((definition) => {
    definition.paths = [...definition.paths.filter((entry) => entry.path !== path), { path, write: access === 'write' }];
    if (selected.read && !definition.tools.some((tool) => tool.kind === 'read_file')) definition.tools = [...definition.tools, { kind: 'read_file' }];
    if (access === 'write' && !definition.tools.some((tool) => tool.kind === 'write_file')) definition.tools = [...definition.tools, { kind: 'write_file' }];
    });
    folder = '';
  }
  function removeFolder(path: string) {
    change((definition) => {
    definition.paths = definition.paths.filter((entry) => entry.path !== path);
    if (!definition.paths.length) definition.tools = definition.tools.filter((tool) => tool.kind !== 'read_file' && tool.kind !== 'write_file');
    else if (!definition.paths.some((claim) => claim.write)) definition.tools = definition.tools.filter((tool) => tool.kind !== 'write_file');
    if (!definition.paths.some((claim) => session.filesystem_roots.some((root) => root.read && (claim.path === root.path || root.path === '/' || claim.path.startsWith(`${root.path}/`))))) definition.tools = definition.tools.filter((tool) => tool.kind !== 'read_file');
    });
  }
</script>

{#snippet proposals()}
  <label class="checkbox-label proposal-choice">
    <input type="checkbox" checked={definition.actions !== null} disabled={directOnly} aria-describedby={canPropose ? help : undefined}
      onchange={(event) => setProposals(event.currentTarget.checked)} />
    {offerDelegation ? 'Delegate this workflow' : 'Let this model propose follow-up tasks'}
  </label>
  {#if canPropose}
    <p class="field-hint" id={help} aria-live="polite">
      {#if directOnly}
        Turn off “Run project checks” to let this model plan follow-up tasks.
      {:else if checking && !definition.actions}
        Leave off to run checks here. When you delegate, the model plans the work and the final task runs the checks.
      {:else if offerDelegation && !definition.actions}
        Leave off for one task. When you delegate, the model plans the work and the daemon runs accepted tasks automatically.
      {:else}
        Within the workflow’s permissions and limits, the daemon can add or change tasks, request stops and finish without asking again.
        {#if offerDelegation}New tasks can use other permitted tools and files. Ongoing review is a separate choice.{/if}
      {/if}
    </p>
  {/if}
  {#if definition.actions && canPropose}
    <label class="checkbox-label proposal-choice">
      <input type="checkbox" checked={definition.actions.automatic_repair} aria-describedby="{help}-retry"
        onchange={(event) => change((next) => { if (next.actions) next.actions.automatic_repair = event.currentTarget.checked; })} />
      Retry proposals with an invalid format
    </label>
    <p class="field-hint" id="{help}-retry">A retry uses the same model, tools and budget. Failed work still needs a separate correction.</p>
  {/if}
{/snippet}

{#if offerDelegation}
  {@render proposals()}
{/if}
{#if permissions && (hasOptions || contract?.supports_tools || contract?.supports_actions)}
  <p class="field-hint permission-summary">{permissions}</p>
{/if}
{#if definition.actions && !canPropose}
  <p class="notice warning" role="alert">
    {steered ? 'This task cannot propose follow-ups under the current objective.' : 'This model cannot propose tasks.'}
    Turn off proposals in Tools &amp; autonomy before submitting.
  </p>
{:else if steered && contract?.supports_actions}
  <p class="field-hint">This task cannot propose follow-ups. Manage ongoing review in Workflow.</p>
{:else if definition.actions && contract?.requires_allow_writes}
  <p class="notice warning">{contract.label} · {effectLabel(contract.side_effect)}. File and tool access still depend on your choices.</p>
{/if}
{#if hasOptions}
<details class="task-permissions"><summary>Tools &amp; autonomy</summary>
  {#if proposalOptions}
    {@render proposals()}
  {/if}
  {#if folderControls}
  <details><summary>Daemon files</summary><p class="field-hint">Attached files are copies. Allow folder access only if the model needs to open files on {session.daemon_name}.</p>
    {#each definition.paths as claim (claim.path)}<div class="permission-row"><span>{session.filesystem_roots?.find((item) => claim.path === item.path || claim.path.startsWith(`${item.path}/`))?.label ?? 'Previously selected folder'}<small>{claim.write ? 'Writing permitted' : 'Read only'} · {claim.path}</small></span><button type="button" class="quiet" onclick={() => removeFolder(claim.path)}>Remove</button></div>{/each}
    {#if canAddFolder}
      <label>Daemon folder<select bind:value={root} onchange={() => access = session.filesystem_roots.find((item) => item.path === root)?.read ? 'read' : 'write'}><option value="">Choose an available folder</option>{#each session.filesystem_roots as item (item.path)}<option value={item.path}>{item.label}{session.filesystem_roots.filter((other) => other.label === item.label).length > 1 ? ` · ${item.path}` : ''}</option>{/each}</select></label>
      {#if root}<label>Subfolder <span class="field-hint">Optional, inside this folder</span><input bind:value={folder} maxlength="256" placeholder="Whole folder" /></label><label>Access<select bind:value={access}>{#if session.filesystem_roots.find((item) => item.path === root)?.read}<option value="read">Read only</option>{/if}{#if session.filesystem_roots.find((item) => item.path === root)?.write}<option value="write">{session.filesystem_roots.find((item) => item.path === root)?.read ? 'Read & write' : 'Write only'}</option>{/if}</select></label><button type="button" onclick={addFolder}>Allow folder access</button>{/if}
    {:else}<p class="field-hint">Folder access is unavailable for this model or connection. Remove any unavailable folders before submitting.</p>{/if}
  </details>
  {/if}
  {#if processControls}
  <details><summary>Other tools</summary>
    {#if session.authoring.some(item => hasWorkerCommand(item) && (process === capabilityKey(item.capability)
      || definition.tools.some(tool => tool.kind === 'process' && capabilityKey(tool.capability) === capabilityKey(item.capability))))}
      <p class="field-hint">A standalone Podman worker can change its installation’s volume at <code>/workspace</code>. Choose a project and use Task access to attach a project folder.</p>
    {/if}
    {#each selectedProcesses as tool (capabilityKey(tool.capability))}<div class="permission-row"><span>{authoring(session, tool.capability)?.label ?? tool.capability.id}</span><button class="quiet" type="button" onclick={() => change((next) => { next.tools = next.tools.filter((entry) => entry.kind !== 'process' || capabilityKey(entry.capability) !== capabilityKey(tool.capability)); })}>Remove</button></div>{/each}
    {#if canAddProcess}<label>Available tool<select bind:value={process}><option value="">Choose a tool</option>{#each processes as tool (capabilityKey(tool.capability))}<option value={capabilityKey(tool.capability)}>{tool.label}</option>{/each}</select></label><button type="button" disabled={!process || definition.tools.length >= 32} onclick={() => { const tool = processes.find((item) => capabilityKey(item.capability) === process); if (tool && !definition.tools.some((entry) => entry.kind === 'process' && capabilityKey(entry.capability) === process)) change((next) => { next.tools = [...next.tools, { kind: 'process', capability: { ...tool.capability } }]; }); process = ''; }}>Allow tool</button>{/if}
  </details>
  {/if}
</details>
{/if}

<style>
  label.proposal-choice { margin-bottom: 4px; }
  .permission-summary { overflow-wrap: anywhere; margin: 0 0 6px; }
</style>
