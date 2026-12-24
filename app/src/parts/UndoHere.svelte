<!-- Under a message: the way back to the files as they were before it, or why there is none. -->
<script lang="ts">
  import { styr } from "../lib/styr.svelte";
  import type { Thread } from "../lib/types";
  import type { Mark } from "../lib/undo.svelte";

  let { thread, mark, words }: { thread: Thread; mark: Mark; words: string } = $props();
  const busy = $derived(thread.state === "working" || thread.state === "needs_you");
  let told = $state(false);
</script>

{#if mark.point !== undefined}
  <button disabled={busy} onclick={() => styr.undo.look(thread.id, mark.point!, words)} title={busy ? "Wait until the agent is done, or stop it first" : "See which files would go back to how they were before this message"}>Undo from here</button>
{:else}
  <button aria-expanded={told} onclick={() => (told = !told)}>No undo here</button>
  {#if told}<span>{mark.why}</span>{/if}
{/if}

<style>
  /* It is at every message, so it stays quiet. */
  button { padding: 0 4px; border-radius: 4px; color: var(--muted); }
  button:hover:not(:disabled) { color: var(--text); text-decoration: underline; }
</style>
