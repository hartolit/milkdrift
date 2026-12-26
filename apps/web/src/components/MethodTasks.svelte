<script lang="ts">
  import type { MethodTemplateDto, TaskSessionDto } from '../lib/protocol.generated';
  import { authoring } from '../lib/canvas';
  import { methodInputLabel } from '../lib/methods';
  import ExecutionDetails from './ExecutionDetails.svelte';

  let { tasks, exports: publications, session }: Pick<MethodTemplateDto, 'tasks' | 'exports'> & { session: TaskSessionDto } = $props();
  function label(alias: string) {
    const title = tasks.find(item => item.alias === alias)?.definition.title;
    return title ? `${title} · ${alias}` : alias;
  }
</script>

{#each tasks as task (task.alias)}
  {@const definition = task.definition}
  {@const executor = authoring(session, definition.capability)}
  <article class="method-step">
    <h3>{definition.title}</h3>
    <p class="field-hint">{task.alias} · {executor?.label ?? definition.capability.id}
      · {definition.capability.id} · {definition.capability.operation} · generation {definition.authoring_generation}
      · {definition.required ? 'Required' : 'Optional'}</p>
    {#if definition.description}<p>{definition.description}</p>{/if}
    <p class="task-instructions">{definition.instructions}</p>
    {#if definition.actions}
      <p class="notice warning">Can propose more tasks{definition.actions.automatic_repair ? ' and request automatic repair' : ''}.</p>
    {/if}
    <ExecutionDetails {definition} {session} preview />
    {#if definition.execution?.kind === 'project' || definition.execution?.kind === 'explicit'}
      <p class="notice warning">Project generation {definition.execution.expected_generation} · {definition.execution.kind === 'project' ? 'Project defaults' : definition.execution.access}</p>
    {/if}
    {#each definition.tools as tool, i (i)}
      <p class="notice warning">Tool · {tool.kind === 'process' ? tool.capability.id : tool.kind.replaceAll('_', ' ')}</p>
    {/each}
    {#each definition.paths as path (path.path)}
      <p class="notice warning">{path.write ? 'Write' : 'Read'} · {path.path}</p>
    {/each}
    <dl class="facts">
      {#each Object.entries(definition.inputs) as [name, input] (name)}
        <dt>{name}</dt><dd>
          {#if input.kind === 'supplied'}{methodInputLabel(input.name)}
          {:else if input.kind === 'task_output'}{label(input.task)} · {input.output}
          {:else if input.kind === 'settled_outcome'}Outcome of {label(input.task)}, including failure
          {:else if input.value.kind === 'text'}{input.value.text}
          {:else}{input.value.kind}{/if}
          {#if 'optional' in input && input.optional} · May be absent{/if}
        </dd>
      {/each}
      {#each definition.dependencies as id (id)}
        <dt>After</dt><dd>{label(id)} · {definition.dependency_predicates[id] === 'settled' ? 'settlement' : 'success'}</dd>
      {/each}
      {#each Object.entries(definition.outputs) as [name, output] (name)}
        <dt>Result</dt><dd>{name} · {output.required ? 'Required' : 'May be absent'} · {output.max_bytes.toLocaleString()} bytes</dd>
      {/each}
    </dl>
  </article>
{/each}
{#if Object.keys(publications).length}
  <h3>Named results</h3>
  <dl class="facts">
    {#each Object.entries(publications) as [name, result] (name)}
      <dt>{name}</dt><dd>{label(result.task)} · {result.output}</dd>
    {/each}
  </dl>
{/if}
