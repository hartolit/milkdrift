<script lang="ts">
  import type { ComponentProps } from 'svelte';
  import DaemonSettings, { type RenameDraft } from './DaemonSettings.svelte';
  import type { StorageAction } from './DaemonCapacity.svelte';
  import type { RetentionAction } from './WorkflowRetention.svelte';

  let props: Omit<ComponentProps<typeof DaemonSettings>, 'draft' | 'storage' | 'retention'> = $props();
  let draft = $state<RenameDraft>({ name: '', dirty: false, pending: null });
  let storage = $state<StorageAction>(null);
  let retention = $state<RetentionAction>(null);
</script>

<DaemonSettings {...props} bind:draft bind:storage bind:retention />
