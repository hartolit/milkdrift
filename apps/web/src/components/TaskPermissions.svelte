<script lang="ts">
  import type { TaskDefinitionDto, TaskSessionDto } from '../lib/protocol.generated';
  import { authoring, capabilityKey, copy } from '../lib/canvas';
  import { hasWorkerCommand } from '../lib/task-input';
  let { definition, session, onchange, onerror, native = true }: { definition: TaskDefinitionDto; session: TaskSessionDto; native?: boolean; onchange: (definition: TaskDefinitionDto) => void; onerror: (message: string) => void } = $props();
  const contract = $derived(authoring(session, definition.capability));
  let root = $state('');
  let folder = $state('');
  let access = $state('read');
  let process = $state('');
  function change(update: (next: TaskDefinitionDto) => void) { const next = copy(definition); update(next); onchange(next); }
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

<details class="task-permissions"><summary>Tools & autonomy</summary>
  {#if contract?.supports_actions || definition.actions}
    <label class="checkbox-label"><input type="checkbox" checked={definition.actions !== null} onchange={(event) => change((next) => { next.actions = event.currentTarget.checked ? { automatic_repair: false } : null; })} /> Let this model propose follow-up tasks</label>
  {/if}
  {#if !contract?.supports_actions}
    <p class="field-hint">This model can answer a question. You can follow up on its answer yourself. For automatic proposals, choose a model that supports them.</p>
  {/if}
  {#if definition.actions && contract?.supports_actions}
    <p class="field-hint">The daemon can start accepted tasks automatically. For repeated reviews, set up ongoing assessment in Workflow.</p>
    <label class="checkbox-label"><input type="checkbox" checked={definition.actions.automatic_repair} onchange={(event) => change((next) => { if (next.actions) next.actions.automatic_repair = event.currentTarget.checked; })} /> Let it retry refused proposals within this workflow’s limits</label>
    {#if definition.actions.automatic_repair}
      <p class="field-hint">This lets the model correct the format of a refused proposal. A failed build or test needs a separate correction.</p>
    {/if}
  {/if}
  {#if native}
  <details><summary>Daemon files</summary><p class="field-hint">Captured input files need no folder access. These permissions let the model use files on the daemon.</p>
    {#each definition.paths as claim (claim.path)}<div class="permission-row"><span>{session.filesystem_roots?.find((item) => claim.path === item.path || claim.path.startsWith(`${item.path}/`))?.label ?? 'Previously selected folder'}<small>{claim.write ? 'Writing permitted' : 'Read only'} · {claim.path}</small></span><button type="button" class="quiet" onclick={() => removeFolder(claim.path)}>Remove</button></div>{/each}
    {#if contract?.supports_file_tools && session.filesystem_roots?.length}
      <label>Daemon folder<select bind:value={root} onchange={() => access = session.filesystem_roots.find((item) => item.path === root)?.read ? 'read' : 'write'}><option value="">Choose an available folder</option>{#each session.filesystem_roots as item (item.path)}<option value={item.path}>{item.label}{session.filesystem_roots.filter((other) => other.label === item.label).length > 1 ? ` · ${item.path}` : ''}</option>{/each}</select></label>
      {#if root}<label>Subfolder <span class="field-hint">Optional, inside this folder</span><input bind:value={folder} maxlength="256" placeholder="Whole folder" /></label><label>Access<select bind:value={access}>{#if session.filesystem_roots.find((item) => item.path === root)?.read}<option value="read">Read only</option>{/if}{#if session.filesystem_roots.find((item) => item.path === root)?.write}<option value="write">{session.filesystem_roots.find((item) => item.path === root)?.read ? 'Read & write' : 'Write only'}</option>{/if}</select></label><button type="button" onclick={addFolder}>Allow folder access</button>{/if}
    {:else if session.filesystem_roots?.length}<p class="field-hint">The selected model and host do not support native file tools. You can still attach a text file as input.</p>
    {:else}<p class="field-hint">No native folders are available with this connection’s permissions.</p>{/if}
  </details>
  {#if contract?.supports_tools || definition.tools.some((tool) => tool.kind === 'process')}
  <details><summary>Other tools</summary>
    {#if session.authoring.some(item => hasWorkerCommand(item) && (process === capabilityKey(item.capability)
      || definition.tools.some(tool => tool.kind === 'process' && capabilityKey(tool.capability) === capabilityKey(item.capability))))}
      <p class="field-hint">A standalone Podman worker can change its installation’s volume at <code>/workspace</code>. Choose a project and use Task access to attach a project folder.</p>
    {/if}
    {#each definition.tools.filter((tool) => tool.kind === 'process') as tool (capabilityKey(tool.capability))}<div class="permission-row"><span>{session.authoring?.find((item) => capabilityKey(item.capability) === capabilityKey(tool.capability))?.label ?? tool.capability.id}</span><button class="quiet" type="button" onclick={() => change((next) => { next.tools = next.tools.filter((entry) => entry.kind !== 'process' || capabilityKey(entry.capability) !== capabilityKey(tool.capability)); })}>Remove</button></div>{/each}
    {#if contract?.supports_tools}<label>Available tool<select bind:value={process}><option value="">Choose a tool</option>{#each session.authoring?.filter((item) => item.category === 'process') ?? [] as tool (capabilityKey(tool.capability))}<option value={capabilityKey(tool.capability)}>{tool.label}</option>{/each}</select></label><button type="button" disabled={!process || definition.tools.length >= 32} onclick={() => { const tool = session.authoring.find((item) => capabilityKey(item.capability) === process); if (tool && !definition.tools.some((entry) => entry.kind === 'process' && capabilityKey(entry.capability) === process)) change((next) => { next.tools = [...next.tools, { kind: 'process', capability: { ...tool.capability } }]; }); process = ''; }}>Allow tool</button>{/if}
  </details>
  {:else}
    <p class="field-hint">This model has no tools. It cannot run commands or edit daemon files.</p>
  {/if}
  {/if}
</details>
