<script lang="ts">
  import type { TaskResultDto } from '../lib/protocol.generated';

  let { outputs, disabled, showIdentity = false, ondownload }: {
    outputs: TaskResultDto['outputs'];
    disabled: boolean;
    showIdentity?: boolean;
    ondownload: (id: string, bytes: number, name: string) => void;
  } = $props();
</script>

{#each Object.entries(outputs) as [name, output] (name)}
  {#if output.available && output.artifact_id}
    <button class="quiet" {disabled} onclick={() => ondownload(output.artifact_id!, output.bytes, name)}>
      Download {name} · {output.bytes} {output.bytes === 1 ? 'byte' : 'bytes'}
    </button>
    {#if output.media_type}<small>{output.media_type}</small>{/if}
    {#if showIdentity}<small>{output.artifact_id}</small>{/if}
  {:else}
    <p class="field-hint">{name} is unavailable.</p>
  {/if}
{/each}

<style>
  button { max-width: 100%; margin-top: 6px; white-space: normal; overflow-wrap: anywhere; font-size: .78rem; }
  small { display: block; color: var(--muted); overflow-wrap: anywhere; }
</style>
