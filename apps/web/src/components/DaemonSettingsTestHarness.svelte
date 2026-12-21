<script lang="ts">
  import type { ComponentProps } from 'svelte';
  import DaemonSettings, { type RenameDraft } from './DaemonSettings.svelte';
  import type { StorageAction } from './DaemonCapacity.svelte';

  let props: Omit<ComponentProps<typeof DaemonSettings>, 'draft' | 'storage'> = $props();
  let draft = $state<RenameDraft>({ name: '', dirty: false, pending: null });
  let storage = $state<StorageAction>(null);
</script>

<DaemonSettings {...props} bind:draft bind:storage />
