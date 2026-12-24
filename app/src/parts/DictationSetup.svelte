<!-- Gets the program and the model for dictation, or takes them away. Only looks: lib/localSpeech.svelte.ts does the work. -->
<script lang="ts">
  import { local } from "../lib/localSpeech.svelte";

  const status = $derived(local.status);
  const size = $derived(status.size ? `${Math.round(status.size / 1e6)} MB` : "");
</script>

{#if size}
  <div class="setup">
    {#if status.state === "absent"}
      {#if status.error}<span class="bad" role="alert">{status.error}</span>{/if}
      <span>Speak in the message box, in Swedish. Your voice stays on this computer.</span>
      <button class="btn quiet" onclick={local.install}>Download dictation, {size} from {status.from?.join(" and ")}</button>
      {#if status.left}<button class="btn quiet" onclick={local.remove}>Remove what is left of it</button>{/if}
    {:else if status.state === "fetching"}
      <span role="status">Downloading dictation, {Math.floor(((status.got ?? 0) / status.size!) * 100)}% of {size}</span>
      <button class="btn quiet" onclick={local.remove}>Cancel download</button>
    {:else}
      <span>Dictation is on this computer. Press Ctrl+D in the message box, or hold it while you speak.</span>
      <button class="btn quiet" onclick={local.remove}>Remove dictation, {size}</button>
    {/if}
  </div>
{/if}

<style>
  .setup { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 12px; margin-top: 16px; padding: 0 16px; font-size: 12px; color: var(--muted); }
  .bad { flex-basis: 100%; color: var(--red); }
</style>
