<script lang="ts">
  import type { WorkflowLimitsDto } from '../lib/protocol.generated';

  let { limits = $bindable() }: { limits: WorkflowLimitsDto } = $props();
</script>

<label>Tasks at once<input type="number" required min="1" step="1" max={limits.tasks} bind:value={limits.concurrent_tasks} /></label>
<label>Tool calls per task<input type="number" required min="1" step="1" bind:value={limits.tool_calls_per_task} /></label>
<p class="field-hint">Tasks share the workflow’s execution time. Before a model starts, the daemon reserves time for every allowed tool call and model reply. Lower these limits if tasks compete for time.</p>
