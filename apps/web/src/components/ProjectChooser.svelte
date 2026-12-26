<script lang="ts">
  import type { ProjectCatalog } from '../lib/projects';
  let { label, empty, value, catalog, onchange, onpage, disabled = false, filter = false }: {
    label: string; empty: string; value: string; catalog: ProjectCatalog;
    onchange: (id: string) => void; onpage: (cursor?: string) => void; disabled?: boolean; filter?: boolean;
  } = $props();
</script>

<div class="project-chooser">
  <label>{label}<select {disabled} {value} onchange={(event) => {
    const choice = event.currentTarget.value;
    event.currentTarget.value = value;
    onchange(choice);
  }}>
    <option value="">{empty}</option>
    {#if filter}<option value="unassociated">No visible project</option>{/if}
    {#if value && value !== 'unassociated' && !catalog.items.some((item) => item.id === value)}
      <option value={value} disabled>{catalog.loading ? 'Loading project…' : 'Project unavailable'}</option>
    {/if}
    {#each catalog.items as project (project.id)}
      <option value={project.id}>{project.name}{catalog.items.some((item) => item.id !== project.id && item.name === project.name) ? ` · ${project.folder}` : ''}</option>
    {/each}
  </select></label>
  {#if catalog.error}<p class="notice warning" role="alert">{catalog.error}</p>{/if}
  {#if catalog.cursor || catalog.error}<button class="quiet" type="button" disabled={disabled || catalog.loading} onclick={() => onpage()}>{catalog.cursor ? 'First projects' : 'Refresh projects'}</button>{/if}
  {#if catalog.next_cursor}<button class="quiet" type="button" disabled={disabled || catalog.loading} onclick={() => onpage(catalog.next_cursor!)}>Next projects</button>{/if}
</div>
