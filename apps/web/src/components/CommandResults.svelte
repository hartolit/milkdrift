<script lang="ts">
  import type { TaskReadDto } from '../lib/protocol.generated';
  import { commandResults } from '../lib/command-results';
  let { task }: { task: TaskReadDto } = $props();
  const report = $derived(commandResults(task));
</script>

{#if task.definition.actions?.require_project_check}
  <p class="field-hint">This task requested checks. Look for the check receipt on the final task.</p>
{/if}
{#if report}
  <p class="notice" class:warning={report.warning}>{report.label}</p>
  {#if report.output}
    <details>
      <summary>Last command output</summary>
      <pre class="result-content">{report.output}</pre>
    </details>
  {/if}
{/if}
