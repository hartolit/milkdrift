<script lang="ts">
  import type { TaskDefinitionDto } from '../lib/protocol.generated';

  let { definition, limit, connected = false, onchange }: {
    definition: TaskDefinitionDto; limit: number; connected?: boolean; onchange: (next: TaskDefinitionDto) => void;
  } = $props();

  const encode = (lines: string) => JSON.stringify({ argv: lines.split('\n') });
  const lines = $derived.by(() => {
    const command = definition.inputs.command;
    if (!command) return '';
    if (connected || command.kind !== 'inline' || command.value.kind !== 'text') return;
    // Keep an existing binding intact unless this editor can represent every byte.
    const text = command.value.text;
    try {
      const argv = JSON.parse(text)?.argv;
      if (Array.isArray(argv) && argv.every(item => typeof item === 'string')) {
        const value = argv.join('\n');
        if (value && !value.includes('\r') && encode(value) === text) return value;
      }
    } catch { return; }
  });

  function edit(value: string) {
    const inputs = { ...definition.inputs };
    if (value) inputs.command = { kind: 'inline', value: { kind: 'text', text: encode(value) } };
    else delete inputs.command;
    onchange({ ...definition, inputs });
  }
</script>

{#if lines !== undefined}
  <label>Worker command<textarea rows="3" maxlength={limit} value={lines}
    placeholder="/usr/bin/pwd" spellcheck="false" oninput={event => edit(event.currentTarget.value)}></textarea></label>
  <p class="field-hint">Enter the absolute path of a program in the worker, then one argument per line. Spaces stay in the same argument. The worker runs this command directly.</p>
{:else}
  <p class="field-hint">The connected command supplies the program and arguments. Remove that input to enter a command here.</p>
{/if}
{#if !definition.execution || definition.execution.kind === 'standalone'}
  <p class="notice">Without a project the worker uses its installation’s volume at <code>/workspace</code>.</p>
{/if}
